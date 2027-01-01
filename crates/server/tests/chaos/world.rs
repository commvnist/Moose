//! People, their devices, the servers and the conversations of one story,
//! and what makes time go by in it.

use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;
use std::time::Duration;

use moose_client::{Engine, Event, Intent, Keys, MoveStage, Signing, ThreadRef, rich};
use moose_core::address::Address;
use moose_core::encryption::GroupMode;
use moose_core::identity::{
    DocumentContent, RecoveryKey, issue_device_certificate, rotate_identity, sign_document,
};
use moose_core::keys::{PublicKey, SigningKey};
use moose_proto::v1::{self as pb, community_entry::Change, content::Kind};
use tokio::sync::{Notify, mpsc};

use super::breaker::Breaker;
use super::clock;
use super::device::{Cut, Device, Disk, IN_VAIN, Line, Net, Posted, Reference, Row, Seat};
use super::host::Host;
use super::restore::Backup;

/// How long one may wait for an answer that never comes, on the machine's
/// own clock, before the story's goes on without it.
const STUCK: Duration = Duration::from_millis(400);
/// How long everything has to be still before time is skipped.
const STILL: Duration = Duration::from_millis(6);
pub const COMMUNITY_CODE: &[u8] = b"welcome";

pub fn copy(key: &SigningKey) -> SigningKey {
    SigningKey::from_seed(&key.to_seed())
}

pub struct Human {
    pub name: String,
    pub identity: SigningKey,
    pub recovery: RecoveryKey,
    /// Every key they had, the newest last.
    pub keys: Vec<PublicKey>,
    pub home: usize,
    pub document: pb::Signed,
    pub version: u64,
    pub revoked: Vec<PublicKey>,
    pub devices_made: usize,
}

/// A file on its way: where to, its sealed bytes, key, secret and text.
type Upload = (usize, u64, Vec<u8>, [u8; 32], [u8; 32], String);

/// The community, or a conversation.
pub struct Place {
    pub kind: pb::SpaceKind,
    pub host: usize,
    pub space: u64,
    /// The invites made for people, by who they are for.
    pub codes: BTreeMap<usize, Vec<u8>>,
    /// When it came to its server.
    pub since: u64,
    /// Nothing is promised for it any more (restore.rs).
    pub gone: bool,
}

impl Place {
    pub fn is_at(&mut self, host: usize, space: u64) {
        if self.host != host {
            self.since = clock::now_ms();
        }
        (self.host, self.space) = (host, space);
    }
}

/// A message somebody wrote.
#[derive(Clone, Debug)]
pub struct Sent {
    pub place: usize,
    pub channel: u64,
    pub reference: Reference,
    pub text: String,
    pub person: usize,
    pub device: u64,
    /// The newest entry of the log its device knew then.
    pub head: u64,
    /// The person was told it couldn't be sent.
    pub refused: Option<String>,
    /// When it was written (Unix ms).
    at: u64,
    /// It was lost with a server that failed, and no longer goes again by
    /// itself: its device slept through the week in which it would have, and
    /// told its author within minutes of being awake.
    pub slept_through: bool,
    /// Nobody promised that it arrives (restore.rs).
    pub unpromised: bool,
}

/// A conversation on its way to another server.
#[derive(Clone, Copy)]
struct Moving {
    to: usize,
    /// When the copy there is asked for again.
    again_at: u64,
    until: u64,
}

/// How long a text goes again by itself after a takeover (taken_over.rs).
const WEEK_MS: u64 = 7 * 24 * 60 * 60 * 1000;
const TOLD_WITHIN_MS: u64 = 10 * 60 * 1000;

/// As worker.ts has them.
const REPLICA_ASK_MS: u64 = 10 * 60 * 1000;
const READ_REPLICA_AFTER_MS: u64 = 5_000;
const RELAY_AGAIN_MS: u64 = 10 * 60 * 1000;
const FAILOVER_AFTER_MS: u64 = 15 * 60 * 1000;
const FAILOVER_AGAIN_MS: u64 = 5 * 60 * 1000;

pub struct World {
    pub hosts: Vec<Host>,
    pub net: Net,
    posted: mpsc::UnboundedReceiver<Posted>,
    pub people: Vec<Human>,
    pub devices: Vec<Device>,
    pub places: Vec<Place>,
    pub sent: Vec<Sent>,
    devices_made: u64,
    /// What each device that was asked to make a conversation makes it for.
    starting: BTreeMap<u64, (pb::SpaceKind, Vec<usize>, String)>,
    /// Which device wrote as what, for messages of devices no longer here.
    pub written: BTreeMap<PublicKey, usize>,
    /// The files on their way: what to send once the server takes them.
    uploads: BTreeMap<(u64, u64), Upload>,
    /// What any device showed at any time.
    pub seen: BTreeSet<Reference>,
    /// Where the join of a device to a place was sent on from.
    sent_on: BTreeMap<(u64, usize), BTreeSet<(usize, u64)>>,
    pub told: Vec<String>,
    /// Faults of the product found as things happen.
    pub wrong: Vec<String>,
    moves: BTreeMap<(u64, usize), Moving>,
    /// People whose account at home has still to get their new keys.
    pub new_keys: BTreeSet<usize>,
    began: u64,
    /// How much time may be skipped at once (ms).
    pub leap: u64,
    /// Copies made of devices, to be put back later.
    pub copies: BTreeMap<u64, BTreeMap<Option<usize>, Disk>>,
    /// The last backup of each server that has one.
    pub backups: BTreeMap<usize, Backup>,
    /// The messages (place, channel, number) that a server lost, or got
    /// back, as it was put back.
    pub lost: BTreeSet<(usize, u64, u64)>,
    /// For how long everything slept so far (ms).
    slept_ms: u64,
    /// When each device last followed each place, less what was slept.
    followed: BTreeMap<(u64, usize), u64>,
    /// The places of those who lost all their devices at once, and those
    /// where nobody else had the names' keys then.
    pub lost_all: BTreeSet<usize>,
    pub names_lost: BTreeSet<usize>,
    /// Texts written by those who knew that these had been removed from the
    /// place, while its server knew them as members: not for them.
    pub not_for: Vec<(usize, BTreeSet<Reference>, BTreeSet<usize>)>,
    pub breakers: Vec<Breaker>,
    /// Who came in by a way that had been closed (restore.rs).
    pub foul_in: Option<PublicKey>,
    /// Nobody uses a right at the server put back that they lost.
    pub all_may: bool,
    /// The device of whoever goes on doing there what they may not, as others
    /// read what they did.
    pub floods: Option<usize>,
    /// What anybody was told was missing or done at a server put back.
    pub shown: Vec<String>,
    /// What somebody's recovery key became since the backup.
    pub recovery_new: Option<moose_proto::v1::RecoveryPublic>,
}

impl World {
    pub async fn new(domains: &[&str], people: usize, mode: GroupMode) -> Self {
        let mut addrs = Vec::new();
        for _ in domains {
            let taken = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
            addrs.push(taken.local_addr().unwrap());
        }
        let mut hosts = Vec::new();
        for (i, domain) in domains.iter().enumerate() {
            let mut ways = Vec::new();
            for (to, other) in domains.iter().enumerate().filter(|(to, _)| *to != i) {
                ways.push(((*other).to_owned(), super::host::Gate::to(addrs[to]).await));
            }
            let mut host = Host::new(domain, addrs[i], ways, mode).await;
            host.start().await;
            hosts.push(host);
        }
        let (posting, posted) = mpsc::unbounded_channel();
        let mut world = World {
            net: Net {
                hosts: addrs,
                wake: Arc::new(Notify::new()),
                posted: posting,
                http: reqwest::Client::builder()
                    .timeout(Duration::from_secs(8))
                    .pool_max_idle_per_host(0)
                    .build()
                    .unwrap(),
            },
            hosts,
            posted,
            people: Vec::new(),
            devices: Vec::new(),
            places: vec![Place {
                kind: pb::SpaceKind::Community,
                host: 0,
                space: 0,
                codes: BTreeMap::new(),
                since: clock::now_ms(),
                gone: false,
            }],
            sent: Vec::new(),
            devices_made: 0,
            starting: BTreeMap::new(),
            written: BTreeMap::new(),
            uploads: BTreeMap::new(),
            sent_on: BTreeMap::new(),
            seen: BTreeSet::new(),
            told: Vec::new(),
            wrong: Vec::new(),
            moves: BTreeMap::new(),
            new_keys: BTreeSet::new(),
            began: clock::now_ms(),
            leap: 2_000,
            copies: BTreeMap::new(),
            backups: BTreeMap::new(),
            lost: BTreeSet::new(),
            slept_ms: 0,
            followed: BTreeMap::new(),
            lost_all: BTreeSet::new(),
            names_lost: BTreeSet::new(),
            not_for: Vec::new(),
            breakers: Vec::new(),
            foul_in: None,
            all_may: false,
            floods: None,
            shown: Vec::new(),
            recovery_new: None,
        };
        for i in 0..people {
            world.meet(i % domains.len());
        }
        world
    }

    pub fn tell(&mut self, what: impl std::fmt::Display) {
        let at = clock::now_ms() - self.began;
        let line = format!("{:>9.1} {what}", at as f64 / 1000.0);
        if std::env::var_os("MOOSE_CHAOS_TELL").is_some() {
            eprintln!("@{} == {line}", clock::now_ms());
        }
        self.told.push(line);
    }

    /// A new person whose account will be at `home`, and a first device.
    fn meet(&mut self, home: usize) {
        const NAMES: [&str; 6] = ["ann", "bob", "cat", "dan", "eve", "fay"];
        let i = self.people.len();
        let (identity, recovery) = (SigningKey::generate(), RecoveryKey::generate());
        let mut human = Human {
            name: NAMES[i].into(),
            keys: vec![identity.public()],
            identity,
            recovery,
            home,
            document: pb::Signed::default(),
            version: 0,
            revoked: Vec::new(),
            devices_made: 0,
        };
        human.version = 1;
        self.written.insert(human.identity.public(), i);
        self.people.push(human);
        self.add_device(i);
    }

    pub fn domain(&self, host: usize) -> String {
        self.hosts[host].domain.clone()
    }

    pub fn devices_of(&self, person: usize) -> Vec<usize> {
        let theirs = |(_, d): &(usize, &Device)| d.person == person;
        self.devices
            .iter()
            .enumerate()
            .filter(theirs)
            .map(|(i, _)| i)
            .collect()
    }

    /// The person's document with the devices they have now, as the newest.
    fn list_devices(&mut self, person: usize) {
        let devices: Vec<pb::Signed> = self
            .devices
            .iter()
            .filter(|d| d.person == person)
            .map(|d| d.certificate.clone())
            .collect();
        let domain = self.domain(self.people[person].home);
        let human = &mut self.people[person];
        human.document = sign_document(
            &human.identity,
            &DocumentContent {
                recovery: human.recovery.public(),
                address: Address::parse(&format!("{}@{domain}", human.name)).unwrap(),
                display_name: human.name.clone(),
                devices,
                revoked: human.revoked.clone(),
                version: human.version,
            },
        );
    }

    fn keys(&self, device: usize) -> Keys {
        let (d, human) = (
            &self.devices[device],
            &self.people[self.devices[device].person],
        );
        Keys {
            identity: copy(&human.identity),
            device: copy(&d.key),
            document: human.document.clone(),
            certificate: d.certificate.clone(),
        }
    }

    /// An engine of `device` for `place`, which gets in by `intent`.
    fn sit(&mut self, device: usize, place: usize, intent: Intent) {
        let (host, space) = (self.places[place].host, self.places[place].space);
        let engine = Engine::in_space(self.keys(device), &self.domain(host), space, intent.clone());
        let mut engine = engine.unwrap();
        engine.set_sealed_sending(true);
        let mut seat = Seat::new(Some(place), host, space, engine, Some(intent));
        self.base_at(device, host);
        let d = &mut self.devices[device];
        if d.lines[host].signed_in && space != 0 {
            seat.engine.open_space(clock::now_ms());
        }
        seat.save();
        d.seats.push(seat);
    }

    /// Makes sure `device` signs in at `host`, whose community it need not
    /// be in.
    fn base_at(&mut self, device: usize, host: usize) {
        if host == 0 || self.devices[device].base(host).is_some() {
            return;
        }
        let engine = Engine::new(self.keys(device), &self.domain(host), Intent::SignIn);
        let mut seat = Seat::new(None, host, 0, engine.unwrap(), Some(Intent::SignIn));
        seat.save();
        self.devices[device].seats.insert(0, seat);
    }

    /// One more device of `person`, which the others list.
    pub fn add_device(&mut self, person: usize) -> usize {
        let human = &mut self.people[person];
        human.devices_made += 1;
        let key = SigningKey::generate();
        let certificate = issue_device_certificate(
            &human.identity,
            key.public(),
            "Laptop",
            clock::now_ms() / 1000,
        );
        let first = self.devices_of(person).is_empty();
        let human = &mut self.people[person];
        if !first {
            human.version += 1;
        }
        let device = Device {
            number: self.devices_made,
            person,
            name: format!("{}{}", human.name, human.devices_made),
            key,
            certificate,
            document: pb::Signed::default(),
            seats: Vec::new(),
            lines: self.hosts.iter().map(|_| Line::new()).collect(),
            away: false,
            run: 0,
            posts: 0,
            requests: BTreeMap::new(),
            refused: BTreeMap::new(),
            largest: 0,
            lately: Default::default(),
        };
        self.devices_made += 1;
        self.devices.push(device);
        self.list_devices(person);
        let at = self.devices.len() - 1;
        self.hand_documents(person);
        let others: BTreeSet<usize> = self
            .devices_of(person)
            .iter()
            .filter(|&&d| d != at)
            .flat_map(|&d| self.devices[d].seats.iter().filter_map(|s| s.place))
            .collect();
        // Everyone signs in at the community's server.
        self.sit(at, 0, Intent::SignIn);
        let home = self.people[person].home;
        self.base_at(at, home);
        for place in others.into_iter().filter(|&p| p != 0) {
            self.sit(at, place, Intent::SignIn);
        }
        at
    }

    /// The person's newest document goes to their devices that are there,
    /// as their app hands it to its engines.
    fn hand_documents(&mut self, person: usize) {
        let document = self.people[person].document.clone();
        for d in self
            .devices
            .iter_mut()
            .filter(|d| d.person == person && !d.away)
        {
            d.document = document.clone();
            for seat in &mut d.seats {
                seat.engine.set_document(document.clone(), clock::now_ms());
            }
        }
    }

    pub fn remove_device(&mut self, device: usize) {
        let gone = self.devices.remove(device);
        for mut line in gone.lines {
            line.close();
        }
        let human = &mut self.people[gone.person];
        human.version += 1;
        human.revoked.push(gone.key.public());
        self.list_devices(gone.person);
        self.hand_documents(gone.person);
    }

    /// The person changes their keys on `device`, or after losing every
    /// device on a new one (`None`): what the others are ends.
    pub fn change_keys(&mut self, person: usize, device: Option<usize>) {
        let now = clock::now_ms();
        let places: BTreeSet<usize> = self
            .devices_of(person)
            .iter()
            .flat_map(|&d| self.devices[d].seats.iter())
            .filter(|s| s.engine.is_member())
            .filter_map(|s| s.place)
            .collect();
        if device.is_none() {
            self.lost_all.extend(&places);
            let left = self.devices.iter().filter(|d| d.person != person);
            let seats: Vec<&Seat> = left.flat_map(|d| &d.seats).collect();
            let has = |place: &&usize| {
                let mut there = seats.iter().filter(|s| s.place == Some(**place));
                there.any(|s| s.is_member() && !super::truth::unnamed(s))
            };
            let lost: Vec<usize> = places.iter().filter(|p| !has(p)).copied().collect();
            self.names_lost.extend(lost);
        }
        let mut held = BTreeMap::new();
        for seat in device.map(|d| &self.devices[d].seats).into_iter().flatten() {
            if let Some(place) = seat.place {
                held.insert(place, seat.engine.snapshot());
            }
        }
        for d in self.devices.extract_if(.., |d| d.person == person) {
            for mut line in d.lines {
                line.close();
            }
        }
        let human = &mut self.people[person];
        human.devices_made += 1;
        let (identity, key) = (SigningKey::generate(), SigningKey::generate());
        let certificate = issue_device_certificate(&identity, key.public(), "Laptop", now / 1000);
        let (statement, document) = rotate_identity(
            &human.recovery,
            &human.document,
            &identity,
            &certificate,
            now / 1000,
        )
        .unwrap();
        human.keys.push(identity.public());
        human.identity = identity;
        human.document = document;
        human.version += 1;
        human.revoked.clear();
        let name = format!("{}{}", human.name, human.devices_made);
        self.written
            .insert(self.people[person].identity.public(), person);
        self.new_keys.insert(person);
        self.devices.push(Device {
            number: self.devices_made,
            person,
            name,
            key,
            certificate,
            document: self.people[person].document.clone(),
            seats: Vec::new(),
            lines: self.hosts.iter().map(|_| Line::new()).collect(),
            away: false,
            run: 0,
            posts: 0,
            requests: BTreeMap::new(),
            refused: BTreeMap::new(),
            largest: 0,
            lately: Default::default(),
        });
        self.devices_made += 1;
        let at = self.devices.len() - 1;
        let intent = |place| match places.contains(&place) {
            true => Intent::Rotate {
                statement: statement.clone(),
            },
            false => Intent::SignIn,
        };
        self.sit(at, 0, intent(0));
        let home = self.people[person].home;
        self.base_at(at, home);
        for &place in places.iter().filter(|&&p| p != 0) {
            self.sit(at, place, intent(place));
        }
        for seat in &mut self.devices[at].seats {
            if let Some(kept) = seat.place.and_then(|p| held.remove(&p)) {
                let before = Engine::restore(&kept, &self.hosts[seat.host].domain).unwrap();
                seat.engine.takes_keys_along(&before);
                seat.save();
            }
        }
    }

    // -- What people do -----------------------------------------------------

    /// Founds the community with the first person's device, and lets the
    /// others in.
    pub async fn found(&mut self, channels: usize) {
        let intent = Intent::Found {
            claim_token: self.hosts[0].claim_token.clone().unwrap(),
            name: "The House".into(),
            invite_code: COMMUNITY_CODE.to_vec(),
        };
        self.devices[0].seats.retain(|s| s.place != Some(0));
        self.sit(0, 0, intent);
        self.until("the community is there", |w| {
            w.devices[0]
                .seats
                .iter()
                .any(|s| s.place == Some(0) && s.intent.is_none())
        })
        .await;
        for i in 1..self.devices.len() {
            self.join(i, 0);
        }
        for i in 0..channels {
            let name = format!("room{i}");
            self.change(
                0,
                0,
                Change::CreateChannel(pb::CreateChannel {
                    name,
                    ..Default::default()
                }),
            );
        }
        self.until("everyone is in", |w| {
            w.devices.iter().all(|d| {
                d.seats
                    .iter()
                    .filter(|s| s.place == Some(0))
                    .all(|s| s.is_member() && s.engine.text_channels().len() == channels + 1)
            })
        })
        .await;
        // An account names an identity the server has seen.
        for human in &self.people {
            sqlx::query(
                "INSERT INTO home_accounts (name, identity_key, user_handle) VALUES ($1, $2, $3)",
            )
            .bind(&human.name)
            .bind(human.identity.public().as_bytes().as_slice())
            .bind(human.name.as_bytes())
            .execute(&self.hosts[human.home].pool)
            .await
            .unwrap();
        }
        self.run(3_000).await;
    }

    /// `device`'s account joins `place`, with a session of its own.
    pub fn join(&mut self, device: usize, place: usize) {
        let person = self.devices[device].person;
        let code = match place {
            0 => COMMUNITY_CODE.to_vec(),
            _ => match self.places[place].codes.get(&person) {
                Some(code) => code.clone(),
                None => return,
            },
        };
        self.sent_on.remove(&(self.devices[device].number, place));
        let d = &mut self.devices[device];
        let before: Vec<Seat> = d.seats.extract_if(.., |s| s.place == Some(place)).collect();
        // Space 0's engine is the connection's: with another one, another.
        if place == 0 {
            d.hang_up(0);
        }
        self.sit(device, place, Intent::Join { invite_code: code });
        let seat = self.devices[device].seats.last_mut().unwrap();
        seat.joined_after = self.sent.len();
        if let Some(before) = before.last() {
            seat.engine.takes_keys_along(&before.engine);
            seat.save();
        }
    }

    pub fn change(&mut self, device: usize, place: usize, change: Change) -> bool {
        let seat = self.devices[device].online_at(place);
        seat.is_some_and(|seat| seat.engine.change(change, clock::now_ms()))
    }

    /// `device` writes `content` in `channel`; the message it will be.
    pub fn say(
        &mut self,
        device: usize,
        place: usize,
        channel: u64,
        content: Kind,
        thread: Option<ThreadRef>,
    ) -> Option<Reference> {
        let seat = self.devices[device].seat_of(place)?;
        let text = match &content {
            Kind::Text(t) => t.body.clone(),
            Kind::Edit(e) => format!("(edit of {}) {}", e.target, e.body),
            Kind::Reaction(r) => format!("(reaction to {}) {}", r.target, r.emoji),
            _ => String::new(),
        };
        let (person, number) = (self.devices[device].person, self.devices[device].number);
        let engine = &mut self.devices[device].seats[seat].engine;
        let head = engine.community()?.head_sequence;
        let reference = engine.send_content(
            channel,
            pb::Content {
                kind: Some(content),
            },
            thread,
            clock::now_ms(),
        );
        self.sent.push(Sent {
            place,
            channel,
            reference,
            text,
            person,
            device: number,
            head,
            refused: None,
            at: clock::now_ms(),
            slept_through: false,
            unpromised: false,
        });
        Some(reference)
    }

    pub fn delete(&mut self, device: usize, place: usize, channel: u64, row: &Row) {
        let Some(seat) = self.devices[device].seat_of(place) else {
            return;
        };
        let seat = &mut self.devices[device].seats[seat];
        let mut named = vec![(row.id, self::reference_of(seat, channel, row.id))];
        for ((c, reference), other) in &seat.rows {
            if *c == channel
                && other.sender == row.sender
                && matches!(other.kind, rich::Kind::Edit { target } if target == row.id)
            {
                named.push((other.id, *reference));
            }
        }
        seat.engine.delete_message(
            channel,
            &named,
            row.thread,
            Signing::IfNeeded,
            clock::now_ms(),
        );
    }

    pub fn attach(&mut self, device: usize, place: usize, channel: u64, text: String) {
        use sha2::Digest;
        if self.devices[device].online_at(place).is_none() {
            return;
        }
        let (key, secret) = (
            moose_core::keys::random_bytes::<32>(),
            moose_core::keys::random_bytes::<32>(),
        );
        let sealed = moose_core::attachment::seal(&key, text.as_bytes());
        let hash = sha2::Sha256::digest(secret).to_vec();
        let d = &mut self.devices[device];
        let size = sealed.len() as u64;
        let handle = d.online_at(place).unwrap().engine.create_upload(
            channel,
            size,
            hash,
            None,
            false,
            clock::now_ms(),
        );
        self.uploads.insert(
            (d.number, handle),
            (place, channel, sealed, key, secret, text),
        );
    }

    /// `device` makes a conversation with `others`.
    pub fn start(&mut self, device: usize, others: Vec<usize>, name: String) {
        let home = self.people[self.devices[device].person].home;
        let kind = if others.len() == 1 {
            pb::SpaceKind::Direct
        } else {
            pb::SpaceKind::Group
        };
        let number = self.devices[device].number;
        if self.starting.contains_key(&number) || !self.devices[device].lines[home].signed_in {
            return;
        }
        let Some(base) = self.devices[device].base(home) else {
            return;
        };
        self.starting.insert(number, (kind, others, name));
        self.devices[device].seats[base]
            .engine
            .create_space(kind, clock::now_ms());
    }

    fn started(&mut self, device: usize, host: usize, space: u64) {
        let (number, person) = (self.devices[device].number, self.devices[device].person);
        let Some((kind, others, name)) = self.starting.remove(&number) else {
            return;
        };
        let codes: BTreeMap<usize, Vec<u8>> = others
            .iter()
            .map(|&p| (p, format!("{name}-for-{p}").into_bytes()))
            .collect();
        let place = self.places.len();
        self.tell(format!("{name} is place {place}, space {space} at {host}"));
        self.places.push(Place {
            kind,
            host,
            space,
            codes: codes.clone(),
            since: clock::now_ms(),
            gone: false,
        });
        let invitees = codes
            .iter()
            .map(|(&p, code)| (self.people[p].identity.public(), code.clone()))
            .collect();
        self.sit(
            device,
            place,
            Intent::Start {
                kind,
                name,
                timer: 0,
                invitees,
            },
        );
        for d in self.devices_of(person) {
            if d != device {
                self.sit(d, place, Intent::SignIn);
            }
        }
        for p in others {
            for d in self.devices_of(p) {
                self.join(d, place);
            }
        }
    }

    // -- What goes wrong ----------------------------------------------------

    /// The app of `device` ends, and starts from what it saved.
    pub fn crash(&mut self, device: usize, from: Option<BTreeMap<Option<usize>, Disk>>) {
        let newest = self.people[self.devices[device].person].document.clone();
        let fresh: Vec<Keys> = self.devices[device]
            .seats
            .iter()
            .map(|_| self.keys(device))
            .collect();
        let domains: Vec<String> = self.hosts.iter().map(|h| h.domain.clone()).collect();
        let d = &mut self.devices[device];
        let older = from.is_some();
        for host in 0..d.lines.len() {
            d.hang_up(host);
        }
        d.run += 1;
        d.posts = 0;
        for (seat, keys) in d.seats.iter_mut().zip(fresh) {
            let disk = match &from {
                Some(from) => from.get(&seat.place).cloned().or_else(|| seat.disk.clone()),
                None => seat.disk.clone(),
            };
            let Some(disk) = disk else { continue };
            let domain = &domains[disk.host];
            let mut engine = Engine::restore(&disk.state, domain).unwrap();
            if !engine.is_member()
                && let Some(intent) = &seat.intent
            {
                engine = Engine::in_space(keys, domain, disk.space, intent.clone()).unwrap();
            } else if let Some(intent) = &seat.intent {
                engine.resume_setup(intent.clone());
            }
            for text in &disk.queued {
                engine.queue_again(text).unwrap();
            }
            engine.set_sealed_sending(true);
            engine.set_document(newest.clone(), clock::now_ms());
            let mut again = Seat::new(
                seat.place,
                disk.host,
                disk.space,
                engine,
                seat.intent.take(),
            );
            again.disk = Some(disk);
            again.taken_from_older = older || seat.taken_from_older;
            again.joined_after = seat.joined_after;
            *seat = again;
        }
    }

    pub fn go_away(&mut self, device: usize) {
        let d = &mut self.devices[device];
        for host in 0..d.lines.len() {
            d.hang_up(host);
        }
        d.away = true;
    }

    pub fn come_back(&mut self, device: usize) {
        let document = self.people[self.devices[device].person].document.clone();
        let d = &mut self.devices[device];
        d.away = false;
        for line in &mut d.lines {
            line.retry_at = 0;
        }
        for seat in &mut d.seats {
            seat.engine.set_document(document.clone(), clock::now_ms());
        }
    }

    pub fn cut(&mut self, device: usize, host: usize, how: Cut) {
        self.devices[device].lines[host].cut = Some(how);
    }

    // -- Time ---------------------------------------------------------------

    /// Everything that can happen now happens. Whether anything did.
    async fn step(&mut self) -> bool {
        let mut moved = false;
        while let Ok(posted) = self.posted.try_recv() {
            moved = true;
            if let Some(d) = self
                .devices
                .iter_mut()
                .find(|d| d.number == posted.device && d.run == posted.run)
            {
                d.answered(posted);
            }
        }
        let now = clock::now_ms();
        let mut i = 0;
        while i < self.devices.len() {
            let d = &mut self.devices[i];
            if d.away {
                i += 1;
                continue;
            }
            for host in 0..d.lines.len() {
                if !d.lines[host].is_up() && d.lines[host].retry_at <= now && d.base(host).is_some()
                {
                    moved |= d.connect(host, &self.net).await;
                }
            }
            for seat in &mut d.seats {
                if seat.again_at.is_some_and(|at| at <= now) {
                    seat.again_at = None;
                    let tries = seat.tries;
                    let (Some(place), Some(intent)) = (seat.place, seat.intent.clone()) else {
                        continue;
                    };
                    d.seats.retain(|s| s.place != Some(place));
                    if place == 0 {
                        d.hang_up(0);
                    }
                    self.sit(i, place, intent);
                    let d = &mut self.devices[i];
                    d.seats.last_mut().unwrap().tries = tries;
                    moved = true;
                    break;
                }
            }
            let d = &mut self.devices[i];
            moved |= d.receive().await;
            d.keep_open();
            self.tend(i);
            let d = &mut self.devices[i];
            let number = d.number;
            for _ in 0..8 {
                let told = self.devices[i].give(&self.net).await;
                if told.is_empty() {
                    break;
                }
                moved = true;
                for (engine, events) in told {
                    for event in events {
                        self.happened(number, engine, event).await;
                    }
                }
                if self.devices.get(i).is_none_or(|d| d.number != number) {
                    break;
                }
                self.watch_logs(i);
            }
            if self.devices.get(i).is_some_and(|d| d.number == number) {
                i += 1;
            }
        }
        moved
    }

    /// `ms` go by on the story's clock, with all that happens meanwhile.
    pub async fn run(&mut self, ms: u64) {
        let end = clock::now_ms() + ms;
        while self.pass(end).await {}
    }

    /// Lets everything happen and then time go on, up to `end`. False once
    /// it is there.
    async fn pass(&mut self, end: u64) -> bool {
        let mut waiting_since: Option<Duration> = None;
        loop {
            if self.step().await {
                waiting_since = None;
                continue;
            }
            // Only once: what comes now is looked at above.
            let quiet = tokio::time::timeout(STILL, self.net.wake.notified())
                .await
                .is_err();
            if !quiet {
                continue;
            }
            if self.hosts.iter().any(Host::is_busy)
                || self.devices.iter().any(|d| !d.away && d.is_waiting())
            {
                let since = *waiting_since.get_or_insert_with(clock::real);
                if clock::real() - since < STUCK {
                    continue;
                }
            }
            break;
        }
        let now = clock::now_ms();
        if now >= end {
            return false;
        }
        // Every engine has just been given this moment.
        for d in self.devices.iter_mut().filter(|d| !d.away) {
            for s in &mut d.seats {
                if s.engine.next_wakeup().is_none_or(|at| at > now) {
                    s.woken_in_vain = 0;
                    continue;
                }
                s.woken_in_vain = s.woken_in_vain.saturating_add(1);
                if s.woken_in_vain == IN_VAIN {
                    self.wrong.push(format!(
                        "{} asks without end to be woken, in {:?}",
                        d.name, s.place
                    ));
                }
            }
        }
        let next = self
            .devices
            .iter()
            .map(Device::next_wakeup)
            .min()
            .unwrap_or(end);
        let next = next.clamp(now + 5, now + self.leap).min(end);
        clock::pass(Duration::from_millis(next - now));
        self.set_clocks().await;
        // The timers of everything here notice.
        tokio::time::sleep(Duration::from_millis(3)).await;
        true
    }

    pub async fn until(&mut self, what: &str, done: impl Fn(&World) -> bool) {
        let end = clock::now_ms() + 300_000;
        while !done(self) {
            assert!(
                clock::now_ms() < end,
                "not within 5 minutes: {what}\n{}",
                self.state()
            );
            let step = clock::now_ms() + 200;
            while self.pass(step).await {}
        }
    }

    async fn set_clocks(&mut self) {
        for host in &self.hosts {
            host.set_clock().await;
        }
        for person in self.new_keys.clone() {
            // Once the server has seen them.
            let human = &self.people[person];
            let moved = sqlx::query(
                "UPDATE home_accounts SET identity_key = $2
                 WHERE name = $1 AND EXISTS (SELECT 1 FROM identities WHERE identity_key = $2)",
            )
            .bind(&human.name)
            .bind(human.identity.public().as_bytes().as_slice())
            .execute(&self.hosts[human.home].pool)
            .await
            .unwrap();
            if moved.rows_affected() > 0 {
                self.new_keys.remove(&person);
            }
        }
    }

    /// Whether a server still has to tell another that it took over a
    /// conversation from it.
    pub async fn takeovers_untold(&self) -> bool {
        for host in &self.hosts {
            if host.has_untold().await {
                return true;
            }
        }
        false
    }

    /// `by` goes by while every machine sleeps, the servers' among them.
    pub async fn sleep(&mut self, by: Duration) {
        self.slept_ms += by.as_millis() as u64;
        let awake = Duration::from_secs(3660);
        clock::sleep_through(by.saturating_sub(awake));
        clock::pass(awake.min(by));
        self.set_clocks().await;
        tokio::time::sleep(Duration::from_millis(10)).await;
        self.run(1_000).await;
    }

    // -- Conversations on other servers ------------------------------------

    /// What the app does by itself for conversations hosted elsewhere
    /// (worker.ts: `askReplica`, `relay`, `readReplica`, `failOver`).
    fn tend(&mut self, device: usize) {
        if self.hosts.len() == 1 {
            return;
        }
        let now = clock::now_ms();
        let home = self.people[self.devices[device].person].home;
        let domains: Vec<String> = self.hosts.iter().map(|h| h.domain.clone()).collect();
        let d = &mut self.devices[device];
        let unreachable = |d: &Device, host: usize, ms: u64| {
            d.lines[host].lost_at.is_some_and(|at| now >= at + ms)
        };
        for i in 0..d.seats.len() {
            let s = &d.seats[i];
            if s.place.is_none_or(|p| p == 0)
                || !s.is_member()
                || self.moves.contains_key(&(d.number, s.place.unwrap()))
            {
                continue;
            }
            let (hub, hub_space) = s.hub();
            if s.reading.is_none() && hub != home && d.lines[home].signed_in {
                let copies = s.engine.community().is_some_and(|c| c.replicas_on_homes);
                if copies && now >= s.replica_asked + REPLICA_ASK_MS {
                    let root = s.engine.root_hash().unwrap();
                    d.seats[i].replica_asked = now;
                    let base = d.base(home).unwrap();
                    d.seats[base]
                        .engine
                        .ask_replica(&domains[hub], hub_space, root, now);
                }
                // The community's own server is connected to anyway.
                let s = &mut d.seats[i];
                if let Some(copy) = s.replica
                    && hub != 0
                    && now >= s.relay_failed_at + RELAY_AGAIN_MS
                    && s.engine.relay_through(&domains[home], copy).is_ok()
                {
                    s.reading = Some((hub, hub_space));
                    s.relayed = true;
                    d.move_seat(i, home, copy);
                    continue;
                }
            }
            let s = &d.seats[i];
            if s.relayed && unreachable(d, home, READ_REPLICA_AFTER_MS) {
                d.unrelay(i, true);
            } else if s.reading.is_none()
                && hub != home
                && unreachable(d, hub, READ_REPLICA_AFTER_MS)
            {
                if let Some(copy) = s.replica
                    && d.lines[home].lost_at.is_none()
                    && d.seats[i].engine.read_at(&domains[home], copy).is_ok()
                {
                    d.seats[i].reading = Some((hub, hub_space));
                    d.move_seat(i, home, copy);
                }
            } else if s.is_read_only() && d.lines[hub].signed_in {
                if d.seats[i].engine.back_to_hub() {
                    d.seats[i].reading = None;
                    d.move_seat(i, hub, hub_space);
                }
            } else if s.is_read_only()
                && d.lines[s.host].signed_in
                && unreachable(d, hub, FAILOVER_AFTER_MS)
            {
                let since = d.lines[hub].lost_at.unwrap();
                let s = &mut d.seats[i];
                if now >= s.reported_at + FAILOVER_AGAIN_MS && s.engine.leave_report(since, now) {
                    s.reported_at = now;
                }
                if now >= s.failed_over_at + FAILOVER_AGAIN_MS && s.engine.fail_over(since, now) {
                    s.failed_over_at = now;
                }
            }
        }
        for ((number, place), at) in self.moves.clone() {
            if number == self.devices[device].number && at.again_at <= now {
                self.ask_move(device, place, at);
            }
        }
    }

    /// Has `device` move `place` to `to`.
    pub fn move_place(&mut self, device: usize, place: usize, to: usize) {
        let now = clock::now_ms();
        self.base_at(device, to);
        self.ask_move(
            device,
            place,
            Moving {
                to,
                again_at: now,
                until: now + 120_000,
            },
        );
    }

    fn ask_move(&mut self, device: usize, place: usize, moving: Moving) {
        let now = clock::now_ms();
        let key = (self.devices[device].number, place);
        let from = self.devices[device]
            .seat_of(place)
            .map(|s| &self.devices[device].seats[s]);
        let Some((from, root)) = from
            .filter(|s| !s.is_read_only())
            .and_then(|s| Some((s.hub(), s.engine.root_hash()?)))
        else {
            self.moves.remove(&key);
            return;
        };
        if now >= moving.until || from.0 == moving.to {
            self.tell(format!(
                "{} gives up moving {place}",
                self.devices[device].name
            ));
            self.moves.remove(&key);
            return;
        }
        self.moves.insert(
            key,
            Moving {
                again_at: now + 15_000,
                ..moving
            },
        );
        let name = self.domain(from.0);
        let d = &mut self.devices[device];
        if d.lines[moving.to].signed_in
            && let Some(base) = d.base(moving.to)
        {
            d.seats[base].engine.ask_move(&name, from.1, root, now);
        }
    }

    /// The conversation of `device` that is `space` at `from`.
    fn known_as(&self, device: usize, from: &str, space: u64) -> Option<usize> {
        let from = self.hosts.iter().position(|h| h.domain == from)?;
        self.devices[device]
            .seats
            .iter()
            .position(|s| s.place.is_some() && s.hub() == (from, space))
    }

    /// `seat` follows its conversation to `space` at `domain`.
    fn follow(&mut self, device: usize, seat: usize, domain: &str, space: u64, won: bool) {
        let to = self.hosts.iter().position(|h| h.domain == domain).unwrap();
        let name = self.devices[device].name.clone();
        let place = self.devices[device].seats[seat].place.unwrap();
        let number = self.devices[device].seats[seat].number;
        self.moves.remove(&(self.devices[device].number, place));
        self.base_at(device, to);
        let d = &mut self.devices[device];
        let seat = d.seats.iter().position(|s| s.number == number).unwrap();
        if won {
            d.seats[seat].rows.clear();
            d.seats[seat].shown.clear();
            d.seats[seat].gone.clear();
        } else {
            if d.seats[seat].relayed {
                d.unrelay(seat, false);
            }
            if let Err(e) = d.seats[seat].engine.move_to(domain, space) {
                self.tell(format!("{name} can't follow {place} to {domain}: {e:?}"));
                return;
            }
        }
        let s = &mut d.seats[seat];
        (s.reading, s.relayed, s.replica, s.replica_asked) = (None, false, None, 0);
        d.move_seat(seat, to, space);
        if won && space == 0 {
            // The app starts it anew there (web/src/worker.ts, `start`).
            d.hang_up(to);
        }
        d.seats[seat].save();
        self.places[place].is_at(to, space);
        let number = self.devices[device].number;
        let awake = clock::now_ms().saturating_sub(self.slept_ms);
        self.followed.insert((number, place), awake);
        self.tell(format!(
            "{name} follows {place} to {domain}{}",
            if won { ", which won" } else { "" }
        ));
    }

    // -- What the engines say -----------------------------------------------

    async fn happened(&mut self, number: u64, seat: u64, event: Event) {
        let Some(i) = self.devices.iter().position(|d| d.number == number) else {
            return;
        };
        let now = clock::now_ms();
        let d = &mut self.devices[i];
        let name = d.name.clone();
        let Some(seat) = d.seats.iter().position(|s| s.number == seat) else {
            return;
        };
        let s = &mut d.seats[seat];
        let place = s.place;
        if s.is_member()
            && let Some(intent) = &s.intent
            && s.has_done(intent)
        {
            s.intent = None;
            s.tries = 0;
        }
        match event {
            Event::SignedIn { .. } if s.space == 0 => {
                let host = s.host;
                d.signed_in(host);
                for other in d
                    .seats
                    .iter_mut()
                    .filter(|s| s.host == host && s.space != 0)
                {
                    other.engine.open_space(now);
                }
            }
            Event::Message(m) => {
                let key = (m.channel, m.reference);
                self.seen.insert(m.reference);
                // A text the server lost with a restore, sent again as its
                // writer never heard that it arrived, takes the place of the
                // first in the app (web/src/worker.ts).
                if let Some(before) = s.shown.insert(key, m.id)
                    && before != m.id
                    && self.hosts[s.host].holds_both(s.space, before, m.id).await
                {
                    self.wrong.push(format!(
                        "{name} shows one message twice in {place:?}, as {before} and {}: {:?}",
                        m.id, m.text
                    ));
                }
                let row = Row {
                    id: m.id,
                    sender: m.sender,
                    device: m.device,
                    time: m.server_time,
                    thread: m.thread,
                    kind: m.kind,
                    text: m.text,
                    target_ref: m.target_ref,
                    hash: m.hash,
                };
                s.rows.insert(key, row);
            }
            Event::MessageDeleted { channel, id } => {
                s.gone.insert((channel, id));
            }
            Event::Failed {
                message,
                unsent,
                channel,
            } => {
                let mut late = String::new();
                if let Some(unsent) = &unsent {
                    let refused = self
                        .sent
                        .iter_mut()
                        .find(|t| t.reference == unsent.reference);
                    if let Some(sent) = refused {
                        sent.refused = Some(message.clone());
                        let followed = self.followed.get(&(number, sent.place));
                        if message.contains("the one that took over doesn't have it")
                            && let Some(at) = followed
                        {
                            let awake = now.saturating_sub(self.slept_ms).saturating_sub(*at);
                            sent.slept_through = now - sent.at > WEEK_MS && awake < TOLD_WITHIN_MS;
                            late = format!(", awake for {awake} ms since it followed");
                        }
                    }
                }
                // Of a reaction it says no more than why: the oldest one that
                // still waits there.
                if unsent.is_none()
                    && let Some(channel) = channel
                    && message == "You're no longer a member of this community."
                    && let Some(waited) = self.sent.iter_mut().find(|t| {
                        t.device == number
                            && Some(t.place) == place
                            && t.channel == channel
                            && t.refused.is_none()
                            && t.text.starts_with("(reaction to ")
                            && !self.seen.contains(&t.reference)
                    })
                {
                    waited.refused = Some(message.clone());
                }
                // Invited before the conversation was set up, which nobody
                // is by our apps.
                if message.contains("invalid log head") {
                    let s = &mut self.devices[i].seats[seat];
                    if s.tries < 8 && matches!(s.intent, Some(Intent::Join { .. })) {
                        s.tries += 1;
                        s.again_at = Some(now + 1_000);
                    }
                }
                self.tell(format!(
                    "{name} is told in {place:?} {channel:?}: {message}{late}"
                ));
            }
            Event::EditRefused { edit, message } => {
                let refused = self.sent.iter_mut().rfind(|t| {
                    t.device == number
                        && t.channel == edit.channel
                        && t.text == format!("(edit of {}) {}", edit.edit.target, edit.edit.body)
                });
                if let Some(sent) = refused {
                    sent.refused = Some(message.clone());
                }
                self.tell(format!("{name}'s edit is refused: {message}"));
            }
            Event::DeletionRefused { message, .. } => {
                self.tell(format!("{name}'s deletion is refused: {message}"))
            }
            Event::ChangeLost { message } => {
                self.tell(format!("{name}'s change is lost: {message}"))
            }
            Event::AdmissionRefused { message } => {
                let again = message.starts_with("Many changes reached this server")
                    || message.ends_with(": already a member.")
                    || (place != Some(0) && message.starts_with("This invite doesn't exist"));
                self.tell(format!("{name} isn't let into {place:?}: {message}"));
                let s = &mut self.devices[i].seats[seat];
                if message.contains("put back to a backup") {
                    s.again_at = Some(now + 60_000);
                } else if again && s.tries < 8 && matches!(s.intent, Some(Intent::Join { .. })) {
                    s.tries += 1;
                    s.again_at = Some(now + 500 + (number * 379) % 1_500);
                }
            }
            Event::OwnDocument { document } => {
                // Theirs is the newest already: only this device made it.
                let _ = document;
            }
            Event::KeysChanged { .. } | Event::DeviceRevoked => {
                self.tell(format!("{name} is told it no longer counts"));
            }
            Event::SpaceCreated { space } => {
                let host = s.host;
                self.started(i, host, space);
            }
            Event::SpaceRefused { message } => {
                self.starting.remove(&number);
                self.tell(format!("{name} can't start a conversation: {message}"));
            }
            Event::ReplicaProgress {
                from,
                space,
                stage,
                to,
            } => {
                if let Some(seat) = self.known_as(i, &from, space) {
                    let home = s_host(&self.devices[i], &self.people);
                    let s = &mut self.devices[i].seats[seat];
                    match stage {
                        MoveStage::Copying => {
                            s.replica_asked = (now + 2_000).saturating_sub(REPLICA_ASK_MS)
                        }
                        MoveStage::Ready => s.replica = Some(to),
                        MoveStage::Moved => s.replica = None,
                    }
                    if stage == MoveStage::Moved && s.relayed && s.host == home {
                        self.devices[i].unrelay(seat, false);
                    }
                }
            }
            Event::ReplicaRefused {
                from,
                space,
                message,
            } => {
                self.tell(format!("{name}'s home keeps no copy: {message}"));
                if let Some(seat) = self.known_as(i, &from, space) {
                    self.devices[i].seats[seat].replica = None;
                    self.devices[i].unrelay(seat, false);
                }
            }
            Event::RelayEnded { reason } => {
                self.tell(format!("{name}'s relay ends: {reason}"));
                self.devices[i].unrelay(seat, true);
            }
            Event::MoveProgress {
                from,
                space,
                stage,
                to,
            } => {
                if let Some(seat) = self.known_as(i, &from, space) {
                    let place = self.devices[i].seats[seat].place.unwrap();
                    let Some(moving) = self.moves.get_mut(&(number, place)) else {
                        return;
                    };
                    match stage {
                        MoveStage::Copying => moving.again_at = now + 1_000,
                        MoveStage::Ready => {
                            moving.again_at = u64::MAX;
                            let domain = self.hosts[moving.to].domain.clone();
                            let engine = &mut self.devices[i].seats[seat].engine;
                            if !engine.move_hub(&domain, to, pb::MoveReason::Manual, now) {
                                self.moves.remove(&(number, place));
                            }
                        }
                        MoveStage::Moved => {
                            self.moves.remove(&(number, place));
                        }
                    }
                }
            }
            Event::MoveRefused { message, .. } => {
                self.tell(format!("{name} can't move {place:?}: {message}"));
                self.moves
                    .retain(|(n, p), _| *n != number || place.is_some_and(|q| q != *p));
            }
            Event::Moved { domain, space } => self.follow(i, seat, &domain, space, false),
            Event::Superseded { domain, space } => self.follow(i, seat, &domain, space, true),
            Event::JoinMoved { domain, space } => {
                let (Some(place), Some(to)) =
                    (place, self.hosts.iter().position(|h| h.domain == domain))
                else {
                    return;
                };
                let from = (s.host, s.space);
                let mut been = self.sent_on.remove(&(number, place)).unwrap_or_default();
                been.insert(from);
                // As in the app (web/src/worker.ts, `sentOn`).
                if been.contains(&(to, space)) {
                    self.tell(format!("{name} is told that {place} is at neither server"));
                    return;
                }
                self.places[place].is_at(to, space);
                self.tell(format!("{name} joins {place} at {domain} instead"));
                self.join(i, place);
                self.sent_on.insert((number, place), been);
            }
            Event::UploadReady {
                handle,
                blob,
                token,
                ..
            } => {
                let host = s.host;
                self.upload(i, host, handle, blob, token).await;
            }
            Event::UploadRefused { handle, message } => {
                self.uploads.remove(&(number, handle));
                self.tell(format!("{name} can't upload: {message}"));
            }
            Event::CallKeys { channel, puts } => {
                let mine = s.engine.device_key();
                let ring = s.keys.entry(channel).or_default();
                for put in puts {
                    if put.device == mine {
                        ring.sends_by = Some((put.slot, put.key));
                    } else {
                        ring.opens.insert((put.device, put.slot), put.key);
                    }
                }
            }
            Event::CallToken { channel, .. } => {
                s.calls.insert(channel);
            }
            Event::CallLeft { channel, message } => {
                s.calls.remove(&channel);
                s.keys.remove(&channel);
                self.tell(format!("{name} is out of the call: {message}"));
            }
            Event::Restored(state) => {
                s.restored = state;
                self.tell(format!("{name}, {place:?} at a server put back: {state:?}"));
            }
            Event::Notice(notice) => {
                self.tell(format!("{name} sees a notice in {place:?}: {notice:?}"))
            }
            Event::LacksKeys { channel, lacks } => {
                if lacks {
                    s.lacks.insert(channel);
                } else {
                    s.lacks.remove(&channel);
                }
                self.tell(format!(
                    "{name} {} keys in {place:?} {channel}",
                    if lacks { "lacks" } else { "has all" }
                ));
            }
            _ => {}
        }
    }

    async fn upload(&mut self, i: usize, host: usize, handle: u64, blob: Vec<u8>, token: String) {
        let number = self.devices[i].number;
        let Some((place, channel, sealed, key, secret, text)) =
            self.uploads.remove(&(number, handle))
        else {
            return;
        };
        let name: String = blob.iter().map(|b| format!("{b:02x}")).collect();
        let put = self
            .net
            .http
            .put(format!("http://{}/v1/media/{name}", self.net.hosts[host]))
            .bearer_auth(&token)
            .body(sealed)
            .send();
        match put.await {
            Ok(answer) if answer.status().is_success() => {
                let file = pb::Attachment {
                    blob,
                    read_secret: secret.to_vec(),
                    key: key.to_vec(),
                    name: "notes.txt".into(),
                    r#type: "text/plain".into(),
                    size: text.len() as u64,
                    ..Default::default()
                };
                let body = pb::Text {
                    body: text,
                    attachments: vec![file],
                    ..Default::default()
                };
                self.say(i, place, channel, Kind::Text(body), None);
            }
            other => self.tell(format!(
                "a file didn't arrive: {:?}",
                other.map(|a| a.status())
            )),
        }
    }

    /// Where every device stands, for a failure's report.
    pub fn state(&self) -> String {
        let mut out = String::new();
        for d in &self.devices {
            out += &format!("{}{}:", d.name, if d.away { " (away)" } else { "" });
            for s in &d.seats {
                let c = s.engine.community();
                out += &format!(
                    " [place {:?} member {} removed {} head {:?} channels {} waits {:?} intent {:?}]",
                    s.place,
                    s.engine.is_member(),
                    s.engine.is_removed(),
                    c.map(|c| c.head_sequence),
                    s.engine.text_channels().len(),
                    s.waits(),
                    s.intent
                        .as_ref()
                        .map(|i| format!("{i:?}").chars().take(6).collect::<String>()),
                );
            }
            for (host, l) in d.lines.iter().enumerate() {
                out += &format!(
                    " line{host} up {} in {} unanswered {:?}",
                    l.is_up(),
                    l.signed_in,
                    l.unanswered
                );
            }
            out += &format!(" refused {:?}\n", d.refused);
        }
        out
    }
}

fn s_host(device: &Device, people: &[Human]) -> usize {
    people[device.person].home
}

pub fn reference_of(seat: &Seat, channel: u64, id: u64) -> Reference {
    let found = seat
        .rows
        .iter()
        .find(|((c, _), row)| *c == channel && row.id == id);
    found.map_or([0; 16], |((_, reference), _)| *reference)
}
