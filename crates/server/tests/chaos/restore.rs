//! A server put back to what it was: by `moose restore`, or as a copy of its
//! disk, of which it knows nothing until its owner says so.
//!
//! What holds then is what docs/self-hosting.md ("Putting a backup back")
//! and docs/other-servers.md ("The same happens in these cases") promise:
//!
//! - Messages the server took since the backup are gone from it. Whoever had
//!   received one keeps it; nobody else gets it. Every other message, and
//!   every one written from then on, is everybody's as ever.
//! - Who joined, left or was removed, and what became of channels and roles,
//!   comes back by itself from people's apps, and then everyone reads and
//!   writes again. Whoever joined unseen by any other app is invited again.
//! - Conversations made since the backup are gone. One that another server
//!   took over by then goes on there, without those who hadn't followed it.
//! - A conversation that went to another server since goes on there, if it
//!   went within the last week. One the server took over since the backup is
//!   only a copy there again: nothing is promised for it.
//! - Someone who changed their keys since makes their account again.
//! - Until the owner says that a disk was put back, nothing written in the
//!   meantime is promised to arrive. Afterwards all of the above holds.
//! - Whoever joins or changes something before the record is back waits, and
//!   gets in or has it done afterwards.

use std::collections::{BTreeMap, BTreeSet};

use moose_client::Restored;
use moose_client::rich::Kind as Shown;
use moose_core::community::JoinPolicy;
use moose_core::keys::PublicKey;
use moose_core::permissions::Permissions;
use moose_proto::v1::{self as pb, community_entry::Change};

use super::breaker::Breaker;
use super::clock;
use super::device::Seat;
use super::world::{COMMUNITY_CODE, World};

const LOST_CODE: &[u8] = b"a way that is closed later";
const WEEK_MS: u64 = 7 * 24 * 60 * 60 * 1000;

/// Where each conversation was when a server was backed up.
pub struct Backup {
    hubs: BTreeMap<usize, usize>,
}

/// What somebody lost since the backup.
pub const FOUL: [&str; 10] = [
    "removed",
    "demoted",
    "banned",
    "an invite",
    "anybody may join",
    "nothing",
    "the offer of the community",
    "a recovery key",
    "removed, and writes without end",
    "their keys",
];
const NOTHING: usize = 5;
const OFFER: usize = 6;
const RECOVERY: usize = 7;
const FLOOD: usize = 8;
const KEYS: usize = 9;

/// Somebody who uses a right at a server put back that they lost since.
pub struct Foul {
    kind: usize,
    /// They leave once they have.
    leaves: bool,
    /// A device of theirs, of whoever is back first, and of the owner.
    mallory: usize,
    first: usize,
    owner: usize,
    /// Whom they give a role, and that.
    eve: PublicKey,
    role: u64,
}

impl World {
    /// Somebody who manages the community, or whom an invite or an open door
    /// lets in, loses that after the backup, and uses it once the server is
    /// back at that and has nobody who knows.
    pub async fn use_a_lost_right(&mut self, kind: usize, leaves: bool, by: u64) -> Option<()> {
        let kind = kind % FOUL.len();
        self.find_places();
        if self.places[0].gone {
            return None;
        }
        self.let_everyone_in().await;
        let here = |w: &World, d: usize| {
            let seat = w.devices[d].seat_of(0).map(|s| &w.devices[d].seats[s]);
            let c = seat.filter(|s| s.is_member() && !w.devices[d].away)?;
            c.engine.community().cloned().map(|c| (c, w.key_of(d)))
        };
        let all = 0..self.devices.len();
        let there: Vec<_> = all.filter_map(|d| Some((d, here(self, d)?))).collect();
        let (owner, (c, own)) = there
            .iter()
            .find(|(_, (c, key))| c.acts_as_owner(key))?
            .clone();
        let mut others = { there.iter() }
            .filter(|(_, (_, key))| *key != own)
            .map(|(d, (_, key))| (*d, *key))
            .collect::<Vec<_>>();
        let turn = by as usize % others.len().max(1);
        others.rotate_left(turn);
        let (mallory, mallorys) = *others.first()?;
        let (eves, eve) = *others.iter().find(|(_, key)| *key != mallorys)?;
        let role = |name: &str| {
            Change::CreateRole(pb::CreateRole {
                name: name.into(),
                permissions: Permissions::ALL.0,
                ..Default::default()
            })
        };
        let of = |who: PublicKey, roles: Vec<u64>| {
            Change::SetMemberRoles(pb::SetMemberRoles {
                member: who.to_vec(),
                roles,
            })
        };
        let policy = |to: pb::JoinPolicy| {
            Change::SetCommunity(pb::SetCommunity {
                join_policy: Some(to as i32),
                ..Default::default()
            })
        };
        // Below all others: the higher one first.
        let mut made = Vec::new();
        for name in ["deputies", "helpers"] {
            let had = here(self, owner)?.0.roles;
            self.change(owner, 0, role(name));
            self.run(10_000).await;
            let c = here(self, owner)?.0;
            made.push(*c.roles.keys().find(|id| !had.contains_key(*id))?);
        }
        let before = match kind {
            3 => Change::CreateInvite(pb::CreateInvite {
                code_hash: moose_core::community::invite_code_hash(LOST_CODE).to_vec(),
                ..Default::default()
            }),
            4 => policy(pb::JoinPolicy::Open),
            OFFER => {
                let recovery = &self.people[self.devices[owner].person].recovery;
                Change::SetCommunity(c.offer(recovery, &mallorys)?)
            }
            // Whoever is back first manages the community, and knows nothing.
            RECOVERY => of(eve, vec![made[0]]),
            _ => of(mallorys, vec![made[0]]),
        };
        let first = if kind == RECOVERY { eves } else { mallory };
        self.change(owner, 0, before);
        self.run(20_000).await;
        self.back_up(0).await;
        for d in self.devices_of(self.devices[first].person) {
            self.go_away(d);
        }
        let member = mallorys.to_vec();
        let after = match kind {
            0 | FLOOD => Change::Kick(pb::Kick {
                member,
                ..Default::default()
            }),
            1 => of(mallorys, vec![]),
            2 => Change::Ban(pb::Ban {
                member,
                ..Default::default()
            }),
            3 => Change::RevokeInvite(pb::RevokeInvite {
                code_hash: moose_core::community::invite_code_hash(LOST_CODE).to_vec(),
            }),
            OFFER => Change::SetCommunity(pb::SetCommunity {
                offer_to: Some(Vec::new()),
                ..Default::default()
            }),
            RECOVERY => {
                let new = moose_core::identity::RecoveryKey::generate();
                let old = &self.people[self.devices[mallory].person].recovery;
                let now = clock::now_ms() / 1000;
                let statement =
                    moose_core::identity::sign_recovery_change(old, mallorys, new.public(), now);
                self.recovery_new = Some(new.public());
                Change::ChangeRecovery(pb::ChangeRecovery {
                    statement: Some(statement),
                })
            }
            NOTHING | KEYS => Change::CreateChannel(pb::CreateChannel {
                name: "since".into(),
                ..Default::default()
            }),
            _ => policy(match c.join_policy {
                JoinPolicy::Open => return None,
                JoinPolicy::InviteOnly => pb::JoinPolicy::InviteOnly,
            }),
        };
        if kind == KEYS {
            // They change them themself, on a new device.
            let new = moose_core::identity::RecoveryKey::generate();
            let mut own = Breaker::new(format!("own{}", self.told.len()));
            let person = &self.people[self.devices[mallory].person];
            let server = self.hosts[0].door().unwrap();
            own.takes_the_place(server, person, new.public()).await;
            own.close();
        } else {
            self.change(owner, 0, after);
        }
        self.run(20_000).await;
        self.tell(format!(
            "{} lost since the backup: {}",
            self.devices[mallory].name, FOUL[kind]
        ));
        let foul = Foul {
            kind,
            leaves: leaves && kind < 3,
            mallory,
            first,
            owner,
            eve,
            role: made[1],
        };
        self.all_may = kind == NOTHING;
        self.put_back(0, true, 3_000, 0, true, Some(&foul)).await;
        // Everybody is back, reads what the server lacks and has, and goes on;
        // what was done wrongly is undone.
        for (d, _) in &there {
            self.come_back(*d);
        }
        self.run(4 * 60_000).await;
        self.floods = (kind == FLOOD).then_some(mallory);
        self.shown.clear();
        for _ in 0..4 {
            self.go_on_with(&[0], true).await;
            self.run(120_000).await;
        }
        self.floods = None;
        self.all_may = false;
        let by_old_keys = |text: &String| text.contains(" left in their place");
        if kind == KEYS && !self.shown.iter().any(by_old_keys) {
            self.wrong.push(format!(
                "nobody is told that somebody left by keys that were replaced: {:?}",
                self.shown
            ));
        }
        let c = self.hosts[0].community(self.places[0].space).await?;
        let wrong = self.wrong.len();
        let gives = kind < 3 || kind == FLOOD;
        if gives && c.is_member(&eve) && c.members[&eve].roles.contains(&foul.role) {
            self.wrong.push(format!(
                "{} still has what somebody gave them who may not",
                self.devices[foul.owner].name
            ));
        }
        if kind == FLOOD && c.is_member(&mallorys) {
            self.wrong
                .push("whoever writes without end can't be removed".into());
        }
        if kind >= 3
            && let Some(new) = self.foul_in.take().filter(|new| c.is_member(new))
        {
            self.wrong
                .push(format!("{new:?} is still in by a way that was closed"));
        }
        if self.wrong.len() > wrong {
            let log = self.devices[owner]
                .seats
                .iter()
                .find(|s| s.place == Some(0));
            let log = log.map(|s| s.engine.log().to_vec()).unwrap_or_default();
            for signed in log.iter().rev().take(10).rev() {
                let (entry, author) = moose_core::community::open_entry(signed).unwrap();
                let what = format!("{:?}", entry.change)
                    .chars()
                    .take(300)
                    .collect::<String>();
                self.tell(format!("{} by {author:?}: {what}", entry.sequence));
            }
            self.tell(format!("the role {}, of {eve:?}", foul.role));
        }
        Some(())
    }

    fn key_of(&self, device: usize) -> PublicKey {
        self.people[self.devices[device].person].identity.public()
    }

    /// They do it, as soon as the server takes it.
    async fn does(&mut self, foul: &Foul) {
        self.run(5_000).await;
        if foul.kind == 3 || foul.kind == 4 {
            let mut new = Breaker::new(format!("foul{}", self.told.len()));
            let code = if foul.kind == 3 { LOST_CODE } else { b"" };
            for _ in 0..30 {
                let server = self.hosts[0].door().unwrap();
                new.open(server, &self.hosts[0].domain).await;
                new.join(code).await;
                self.run(5_000).await;
                new.open(self.hosts[0].door().unwrap(), &self.hosts[0].domain)
                    .await;
                if new.channels().await.is_some() {
                    break;
                }
            }
            new.close();
            self.tell(format!("{} came in by a way that was closed", new.name));
            self.foul_in = Some(new.identity());
            return;
        }
        if foul.kind == NOTHING {
            // Under the numbers of what the owner made since the backup, too.
            let role = Change::CreateRole(pb::CreateRole {
                name: "readers".into(),
                permissions: Permissions::VIEW_CHANNEL.0,
                ..Default::default()
            });
            let channel = Change::CreateChannel(pb::CreateChannel {
                name: "plans".into(),
                ..Default::default()
            });
            let invite = Change::CreateInvite(pb::CreateInvite {
                code_hash: moose_core::community::invite_code_hash(LOST_CODE).to_vec(),
                ..Default::default()
            });
            for change in [channel, role, invite] {
                self.change(foul.mallory, 0, change);
                self.run(10_000).await;
            }
        }
        if foul.kind == OFFER {
            let from = self.key_of(foul.owner).to_vec();
            self.change(foul.mallory, 0, Change::TakeOver(pb::TakeOver { from }));
            self.run(20_000).await;
            let c = self.hosts[0].community(self.places[0].space).await;
            if c.is_none_or(|c| c.owner != self.key_of(foul.mallory)) {
                self.wrong
                    .push("a story of a lost right came to nothing: nobody took over".into());
            }
            return;
        }
        if foul.kind == RECOVERY {
            let new = self.recovery_new.take().unwrap();
            let mut thief = Breaker::new(format!("foul{}", self.told.len()));
            let mut is_in = false;
            // Until the server takes changes again.
            for _ in 0..30 {
                let old = &self.people[self.devices[foul.mallory].person];
                let server = self.hosts[0].door().unwrap();
                thief.takes_the_place(server, old, new.clone()).await;
                thief.close();
                self.run(5_000).await;
                let c = self.hosts[0].community(self.places[0].space).await;
                is_in = c.is_some_and(|c| c.is_member(&thief.identity()));
                if is_in {
                    break;
                }
            }
            if !is_in {
                self.wrong.push(
                    "a story of a lost right came to nothing: nobody took their place".into(),
                );
            }
            return;
        }
        if foul.kind == KEYS {
            self.change(foul.mallory, 0, Change::Leave(pb::Leave::default()));
            self.run(20_000).await;
            let c = self.hosts[0].community(self.places[0].space).await;
            if c.is_none_or(|c| c.is_member(&self.key_of(foul.mallory))) {
                self.wrong
                    .push("a story of a lost right came to nothing: nobody left".into());
            }
            return;
        }
        let gives = Change::SetMemberRoles(pb::SetMemberRoles {
            member: foul.eve.to_vec(),
            roles: vec![foul.role],
        });
        self.change(foul.mallory, 0, gives);
        self.run(20_000).await;
        let c = self.hosts[0].community(self.places[0].space).await;
        let has = c.and_then(|c| Some(c.members.get(&foul.eve)?.roles.contains(&foul.role)));
        if has != Some(true) {
            self.wrong
                .push("a story of a lost right came to nothing: it wasn't used".into());
        }
        if foul.leaves {
            self.change(foul.mallory, 0, Change::Leave(pb::Leave::default()));
            self.run(10_000).await;
        }
    }

    pub async fn back_up(&mut self, host: usize) {
        self.find_places();
        self.hosts[host].back_up().await;
        let hubs = self.places.iter().map(|p| p.host).enumerate().collect();
        self.backups.insert(host, Backup { hubs });
    }

    /// Whoever is on their way into a conversation gets there, if they can
    /// within two minutes.
    pub async fn let_everyone_in(&mut self) {
        for _ in 0..24 {
            let coming = |s: &Seat| s.place.is_some_and(|p| p > 0) && s.is_on_its_way();
            if !self
                .devices
                .iter()
                .any(|d| !d.away && d.seats.iter().any(coming))
            {
                break;
            }
            self.run(5_000).await;
        }
    }

    /// `host` is what it was when it was backed up, and its owner says so at
    /// once if `declared`, or after people went on for `meanwhile` ms.
    ///
    /// Whoever knows of changes that the backup lacks comes back `late`: once
    /// somebody joined without them.
    pub async fn put_back(
        &mut self,
        host: usize,
        declared: bool,
        down: u64,
        meanwhile: u64,
        late: bool,
        foul: Option<&Foul>,
    ) {
        self.let_everyone_in().await;
        self.find_places();
        if declared {
            self.hosts[host].stop().await;
        } else {
            self.hosts[host].kill();
        }
        self.run(down).await;
        let numbered = self.hosts[host].last_number().await;
        self.forget_since(host);
        self.note_lost(host).await;
        self.hosts[host].put_back().await;
        if declared {
            self.hosts[host].say_it_went_back(Some(numbered)).await;
        }
        self.hosts[host].start().await;
        self.tell(format!("server {host} is what it was at its backup"));
        if !declared {
            let written = self.sent.len();
            self.everyone_writes(host, "before the owner says so").await;
            self.run(meanwhile).await;
            self.everyone_writes(host, "before the owner says so").await;
            self.run(3_000).await;
            self.hosts[host].stop().await;
            self.note_lost(host).await;
            self.promise_nothing(host, written);
            self.hosts[host].say_it_went_back(None).await;
            self.hosts[host].start().await;
            self.tell(format!("the owner says that server {host} went back"));
        }
        // They make their accounts again.
        let homes = (0..self.people.len()).filter(|&p| self.people[p].home == host);
        self.new_keys.extend(homes.collect::<Vec<_>>());
        let knew = self.who_knows_the_record().await;
        if late {
            let more = self.who_knows_more().await;
            more.into_iter().for_each(|d| self.go_away(d));
        }
        let stranger = self.a_stranger_is_first(host).await;
        if let Some(foul) = foul {
            self.come_back(foul.first);
        }
        if late {
            self.goes_on_without().await;
        }
        if let Some(foul) = foul {
            self.does(foul).await;
        }
        self.get_the_record_back(host).await;
        if let Some(stranger) = stranger {
            self.the_stranger_gets_in(stranger, &knew).await;
        }
    }

    /// Somebody opens an invite to the community before any member's app is
    /// back. Whatever the server answers, no change may be lost by it.
    async fn a_stranger_is_first(&mut self, host: usize) -> Option<Breaker> {
        if host != 0 || self.places[0].gone {
            return None;
        }
        let mut stranger = Breaker::new(format!("new{}", self.told.len()));
        for _ in 0..3 {
            let server = self.hosts[0].door().unwrap();
            stranger.open(server, &self.hosts[0].domain).await;
            stranger.join(COMMUNITY_CODE).await;
            self.run(300).await;
        }
        Some(stranger)
    }

    /// The devices whose record of the community goes as far as the server's.
    async fn who_knows_the_record(&self) -> Vec<usize> {
        let has = self.hosts[0].record(0).await;
        let knows = |s: &Seat| {
            s.place == Some(0)
                && s.is_member()
                && (s.engine.community()).is_some_and(|c| c.head_sequence >= has)
        };
        (0..self.devices.len())
            .filter(|&d| self.devices[d].seats.iter().any(knows))
            .collect()
    }

    /// The devices whose record of the community goes further than the
    /// server's.
    async fn who_knows_more(&self) -> Vec<usize> {
        let has = self.hosts[0].record(0).await;
        let knows = |s: &Seat| {
            s.place == Some(0) && s.engine.community().is_some_and(|c| c.head_sequence > has)
        };
        let all = 0..self.devices.len();
        all.filter(|&d| self.devices[d].seats.iter().any(knows))
            .collect()
    }

    /// Somebody joins as soon as the server takes that, and those who are
    /// here write.
    async fn goes_on_without(&mut self) {
        let had = self.hosts[0].record(0).await;
        for _ in 0..80 {
            let mut new = Breaker::new(format!("late{}", self.told.len()));
            let server = self.hosts[0].door().unwrap();
            new.open(server, &self.hosts[0].domain).await;
            new.join(COMMUNITY_CODE).await;
            new.close();
            self.run(10_000).await;
            if self.hosts[0].record(0).await > had {
                self.tell("server 0 went on without what others know");
                break;
            }
        }
        self.everyone_writes(0, "after the server went on").await;
    }

    /// Whoever had to wait is let in a few minutes later, or the next day
    /// where none of those who `knew` the record are back in: they joined
    /// after the backup, or their apps are gone.
    async fn the_stranger_gets_in(&mut self, mut stranger: Breaker, knew: &[usize]) {
        let until = clock::now_ms() + 12 * 60_000;
        loop {
            let server = self.hosts[0].door().unwrap();
            stranger.open(server, &self.hosts[0].domain).await;
            if stranger.channels().await.is_some() {
                break;
            }
            if clock::now_ms() > until {
                let name = &stranger.name;
                let back = |&d: &usize| {
                    let d = &self.devices[d];
                    let seat = d.seat_of(0).map(|s| &d.seats[s]);
                    !d.away && seat.is_some_and(|s| s.is_member() && s.restored == Restored::Over)
                };
                if knew.iter().any(back) {
                    self.wrong
                        .push(format!("{name} isn't let in long after the restore"));
                } else {
                    self.tell(format!(
                        "{name} waits for the next day: nobody knew the record"
                    ));
                }
                break;
            }
            stranger.join(COMMUNITY_CODE).await;
            self.run(5_000).await;
        }
        stranger.close();
        self.breakers.push(stranger);
    }

    /// Notes which conversations nothing is promised for any more.
    fn forget_since(&mut self, host: usize) {
        let backup = &self.backups[&host];
        let now = clock::now_ms();
        let mut told = Vec::new();
        // Those whose apps didn't follow it from that server yet.
        let seats = self.devices.iter().flat_map(|d| &d.seats);
        let there = seats.filter(|s| s.is_member() && s.hub().0 == host);
        let left_at: BTreeSet<usize> = there.filter_map(|s| s.place).collect();
        for (i, place) in self.places.iter_mut().enumerate() {
            let was = backup.hubs.get(&i);
            let why = if was.is_none() && left_at.contains(&i) {
                "was made since, and not everyone followed it from there"
            } else if place.host == host && was.is_none() {
                "was made since"
            } else if place.host == host && was != Some(&host) {
                "came to that server since"
            } else if place.host != host && was == Some(&host) && place.since + WEEK_MS < now {
                "left that server more than a week ago"
            } else {
                continue;
            };
            place.gone = true;
            told.push(format!("nothing is promised for {i}, which {why}"));
        }
        for line in told {
            self.tell(line);
        }
    }

    /// Notes the messages that the server and the backup don't both have.
    async fn note_lost(&mut self, host: usize) {
        for (space, channel, id) in self.hosts[host].changed_since().await {
            let here = |p: &super::world::Place| p.host == host && p.space == space;
            if let Some(place) = self.places.iter().position(here) {
                self.lost.insert((place, channel, id));
                // With a deletion goes what it had taken away.
                let seats = self.devices.iter().flat_map(|d| &d.seats);
                let seats = seats.filter(|s| s.place == Some(place));
                let rows = seats.flat_map(|s| s.rows.values());
                let taken = rows.filter_map(|r| match r.kind {
                    Shown::Deletion { target } if r.id == id => Some((place, channel, target)),
                    _ => None,
                });
                self.lost.extend(taken);
            }
        }
    }

    /// What the server at `host` took since the message numbered `from` was
    /// written may never have arrived; what still waits to go must.
    fn promise_nothing(&mut self, host: usize, from: usize) {
        let mut waiting = Vec::new();
        for seat in self.devices.iter().flat_map(|d| &d.seats) {
            waiting.extend(seat.engine.queued().iter().map(|u| u.reference));
        }
        let mut before = Vec::new();
        for (n, sent) in self.sent.iter_mut().enumerate() {
            let here = self.places[sent.place].host == host;
            if here && !self.seen.contains(&sent.reference) && !waiting.contains(&sent.reference) {
                sent.unpromised = true;
                if n < from {
                    before.push(sent.text.clone());
                }
            }
        }
        if !before.is_empty() {
            self.tell(format!("on their way as the disk was put back: {before:?}"));
        }
    }

    /// The longest record of `place` that any app at hand has.
    fn record(&self, place: usize, away: bool) -> u64 {
        let seats = self
            .devices
            .iter()
            .filter(|d| d.away == away)
            .flat_map(|d| &d.seats);
        seats
            .filter(|s| s.place == Some(place) && s.is_member())
            .filter_map(|s| s.engine.community())
            .map(|c| c.head_sequence)
            .max()
            .unwrap_or(0)
    }

    /// People open their apps, and wait until the server has what those know.
    async fn get_the_record_back(&mut self, host: usize) {
        let here: Vec<usize> = (0..self.places.len())
            .filter(|&p| self.places[p].host == host && !self.places[p].gone)
            .collect();
        // Whoever alone knows of something has to be there.
        if here
            .iter()
            .any(|&p| self.record(p, true) > self.record(p, false))
        {
            for d in 0..self.devices.len() {
                if self.devices[d].away {
                    self.come_back(d);
                }
            }
        }
        let mut short = Vec::new();
        for round in 0..60 {
            self.run(10_000).await;
            short.clear();
            for &place in &here {
                let has = self.hosts[host].record(self.places[place].space).await;
                let known = self.record(place, false);
                if has < known {
                    short.push(format!(
                        "server {host} lacks changes to {place} that apps know of: it has {has} of {known}"
                    ));
                }
            }
            if short.is_empty() && !self.is_setting_up(&here) {
                break;
            }
            if round == 30 {
                self.invite_the_unseen(&here);
                self.go_on_with(&here, false).await;
            }
        }
        self.wrong.extend(short);
        self.tell(format!("server {host} has its record again"));
    }

    fn is_setting_up(&self, places: &[usize]) -> bool {
        let seats = self
            .devices
            .iter()
            .filter(|d| !d.away)
            .flat_map(|d| &d.seats);
        seats
            .filter(|s| s.place.is_some_and(|p| places.contains(&p)))
            .any(|s| s.restored != Restored::Over && !s.engine.is_removed())
    }

    /// Whoever is asked whether to go on with a server's older state does,
    /// or, unless `all` do, every other one leaves it for later. What they
    /// are shown has to name everybody who was removed and is in again.
    pub async fn go_on_with(&mut self, places: &[usize], all: bool) {
        for d in 0..self.devices.len() {
            for s in 0..self.devices[d].seats.len() {
                let seat = &self.devices[d].seats[s];
                let Some(place) = seat.place.filter(|p| places.contains(p)) else {
                    continue;
                };
                let Some(lacks) = seat.engine.went_on() else {
                    continue;
                };
                let name = self.devices[d].name.clone();
                if !lacks.readable {
                    self.tell(format!("{name} can't go on yet: {lacks:?}"));
                    continue;
                }
                let (host, space) = (self.places[place].host, self.places[place].space);
                let Some(theirs) = self.hosts[host].community(space).await else {
                    continue;
                };
                let seat = &self.devices[d].seats[s];
                let Some(ours) = seat.engine.community() else {
                    continue;
                };
                let known = |key: &&PublicKey| ours.knew_person(key, &theirs);
                let back: Vec<PublicKey> = { theirs.members.keys() }
                    .filter(|key| !ours.has_person(key, &theirs))
                    .filter(known)
                    .copied()
                    .collect();
                let is_in = lacks.missing.iter().filter(|m| m.is_in);
                let is_in: usize = is_in.map(|m| m.count).sum();
                if back.len() > is_in {
                    self.wrong.push(format!(
                        "{name} isn't told of all {} who are in {place} again: {lacks:?}",
                        back.len()
                    ));
                }
                let waiting = seat.engine.queued().iter().map(|u| u.reference).collect();
                let out: BTreeSet<usize> = (0..self.people.len())
                    .filter(|&p| back.contains(&self.people[p].identity.public()))
                    .collect();
                self.not_for.push((place, waiting, out));
                if !all && d % 2 == 1 {
                    self.tell(format!("{name} leaves for later: {lacks:?}"));
                    continue;
                }
                self.tell(format!("{name} goes on without {lacks:?}"));
                if self.all_may && lacks.missing.iter().any(|m| m.undue) {
                    (self.wrong).push(format!("{name} is asked about what everybody may"));
                }
                (self.shown).extend(lacks.missing.iter().map(|m| m.text.clone()));
                if let Some(mallory) = self.floods {
                    // As they read that, there is more by the time they press.
                    let had = self.hosts[host].record(space).await;
                    for n in 0..3_u8 {
                        let mut code = LOST_CODE.to_vec();
                        code.extend([n, u8::try_from(had % 251).unwrap()]);
                        let invite = Change::CreateInvite(pb::CreateInvite {
                            code_hash: moose_core::community::invite_code_hash(&code).to_vec(),
                            ..Default::default()
                        });
                        self.change(mallory, 0, invite);
                        self.run(5_000).await;
                    }
                    let more = self.hosts[host].record(space).await > had;
                    self.tell(format!("while {name} reads it, more is done there: {more}"));
                }
                let seat = &mut self.devices[d].seats[s];
                if seat.engine.go_on(&lacks.id) {
                    seat.agreed = lacks.missing.into_iter().map(|m| m.text).collect();
                    seat.agreed.extend(lacks.also);
                    // Nothing of it was named one by one.
                    seat.agreed.push(String::new());
                }
            }
        }
    }

    /// Nobody got a text by someone who knew that they had been removed.
    pub fn check_not_for(&self, wrong: &mut Vec<String>) {
        for (place, texts, out) in &self.not_for {
            for d in self.devices.iter().filter(|d| out.contains(&d.person)) {
                let Some(seat) = d.seat_of(*place).map(|s| &d.seats[s]) else {
                    continue;
                };
                // Let in again since, they are told the older ones.
                if seat.is_member() {
                    continue;
                }
                for ((_, reference), row) in &seat.rows {
                    if texts.contains(reference) {
                        wrong.push(format!(
                            "{} reads {:?} in {place}, whose author knew them as removed",
                            d.name, row.text
                        ));
                    }
                }
            }
        }
    }

    /// Those whom no other app saw join are invited again.
    fn invite_the_unseen(&mut self, places: &[usize]) {
        for &place in places {
            for d in 0..self.devices.len() {
                let unseen = self.devices[d]
                    .seat_of(place)
                    .is_some_and(|s| self.devices[d].seats[s].restored == Restored::JoinLost);
                if unseen {
                    self.tell(format!(
                        "{} is invited to {place} again",
                        self.devices[d].name
                    ));
                    self.join(d, place);
                }
            }
        }
    }
}
