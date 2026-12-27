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
//! - Conversations made since the backup are gone.
//! - A conversation that went to another server since goes on there, if it
//!   went within the last week. One the server took over since the backup is
//!   only a copy there again: nothing is promised for it.
//! - Someone who changed their keys since makes their account again.
//! - Until the owner says that a disk was put back, nothing written in the
//!   meantime is promised to arrive. Afterwards all of the above holds.
//! - Whoever joins or changes something before the record is back waits, and
//!   gets in or has it done afterwards.

use std::collections::BTreeMap;

use moose_client::Restored;

use super::breaker::Breaker;
use super::clock;
use super::device::Seat;
use super::world::{COMMUNITY_CODE, World};

const WEEK_MS: u64 = 7 * 24 * 60 * 60 * 1000;

/// Where each conversation was when a server was backed up.
pub struct Backup {
    hubs: BTreeMap<usize, usize>,
}

impl World {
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
    pub async fn put_back(&mut self, host: usize, declared: bool, down: u64, meanwhile: u64) {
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
        let stranger = self.a_stranger_is_first(host).await;
        self.get_the_record_back(host).await;
        if let Some(stranger) = stranger {
            self.the_stranger_gets_in(stranger).await;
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

    /// Whoever had to wait is let in a few minutes later.
    async fn the_stranger_gets_in(&mut self, mut stranger: Breaker) {
        let until = clock::now_ms() + 12 * 60_000;
        loop {
            let server = self.hosts[0].door().unwrap();
            stranger.open(server, &self.hosts[0].domain).await;
            if stranger.channels().await.is_some() {
                break;
            }
            if clock::now_ms() > until {
                let name = &stranger.name;
                self.wrong
                    .push(format!("{name} isn't let in long after the restore"));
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
        for (i, place) in self.places.iter_mut().enumerate() {
            let was = backup.hubs.get(&i);
            let why = if place.host == host && was.is_none() {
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
