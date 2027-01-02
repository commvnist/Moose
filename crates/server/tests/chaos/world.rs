//! People, their devices, the server and the conversations of one story,
//! and what makes time go by in it.

use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;
use std::time::Duration;

use moose_client::{Engine, Event, Intent, Keys, Signing, ThreadRef, rich};
use moose_core::encryption::GroupMode;
use moose_core::keys::{PublicKey, SigningKey};
use moose_core::testing::Person;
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

/// Hands `who`'s account and secrets to what runs on this device.
impl Device {
    fn takes(&mut self, who: &Person) {
        let (account, now) = (who.state.to_proto(0), clock::now_ms());
        for seat in &mut self.seats {
            seat.engine.take_account(&account, now);
            seat.engine.set_secrets(who.secrets.clone(), now);
        }
    }
}

pub struct Human {
    pub name: String,
    /// Their account, at a device they have.
    pub who: Person,
    pub devices_made: usize,
}

/// A file on its way: where to, its sealed bytes, key, secret and text.
type Upload = (usize, u64, Vec<u8>, [u8; 32], [u8; 32], String);

/// The community, or a conversation.
pub struct Place {
    pub kind: pb::SpaceKind,
    pub space: u64,
    /// The invites made for people, by who they are for.
    pub codes: BTreeMap<usize, Vec<u8>>,
    /// Nothing is promised for it any more (restore.rs).
    pub gone: bool,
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
    /// Nobody promised that it arrives (restore.rs).
    pub unpromised: bool,
}

pub struct World {
    pub host: Host,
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
    pub told: Vec<String>,
    /// Faults of the product found as things happen.
    pub wrong: Vec<String>,
    /// People whose account has still to be made.
    pub new_here: BTreeSet<usize>,
    began: u64,
    /// How much time may be skipped at once (ms).
    pub leap: u64,
    /// Copies made of devices, to be put back later.
    pub copies: BTreeMap<u64, BTreeMap<usize, Disk>>,
    /// The server's last backup.
    pub backup: Option<Backup>,
    /// The messages (place, channel, number) that the server lost, or
    /// got back, as it was put back.
    pub lost: BTreeSet<(usize, u64, u64)>,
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
}

impl World {
    pub async fn new(people: usize, mode: GroupMode) -> Self {
        let taken = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = taken.local_addr().unwrap();
        drop(taken);
        let mut host = Host::new("a.example", addr, mode).await;
        host.start().await;
        let (posting, posted) = mpsc::unbounded_channel();
        let mut world = World {
            net: Net {
                host: addr,
                wake: Arc::new(Notify::new()),
                posted: posting,
                http: reqwest::Client::builder()
                    .timeout(Duration::from_secs(8))
                    .pool_max_idle_per_host(0)
                    .build()
                    .unwrap(),
            },
            host,
            posted,
            people: Vec::new(),
            devices: Vec::new(),
            places: vec![Place {
                kind: pb::SpaceKind::Community,
                space: 0,
                codes: BTreeMap::new(),
                gone: false,
            }],
            sent: Vec::new(),
            devices_made: 0,
            starting: BTreeMap::new(),
            written: BTreeMap::new(),
            uploads: BTreeMap::new(),
            seen: BTreeSet::new(),
            told: Vec::new(),
            wrong: Vec::new(),
            new_here: BTreeSet::new(),
            began: clock::now_ms(),
            leap: 2_000,
            copies: BTreeMap::new(),
            backup: None,
            lost: BTreeSet::new(),
            lost_all: BTreeSet::new(),
            names_lost: BTreeSet::new(),
            not_for: Vec::new(),
            breakers: Vec::new(),
            foul_in: None,
            all_may: false,
            floods: None,
            shown: Vec::new(),
        };
        for _ in 0..people {
            world.meet();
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

    /// A new person, and a first device.
    fn meet(&mut self) {
        const NAMES: [&str; 6] = ["ann", "bob", "cat", "dan", "eve", "fay"];
        let i = self.people.len();
        let mut who = Person::at(clock::now_ms() / 1000);
        who.name = NAMES[i].into();
        self.written.insert(who.id(), i);
        self.people.push(Human {
            name: NAMES[i].into(),
            who,
            devices_made: 0,
        });
        self.new_here.insert(i);
        self.add_device(i);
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

    fn keys(&self, device: usize) -> Keys {
        let d = &self.devices[device];
        let who = &self.people[d.person].who;
        Keys {
            secrets: who.secrets.clone(),
            device: copy(&d.key),
            account: Arc::new(who.state.clone()),
        }
    }

    /// An engine of `device` for `place`, which gets in by `intent`.
    fn sit(&mut self, device: usize, place: usize, intent: Intent) {
        let space = self.places[place].space;
        let engine = Engine::in_space(self.keys(device), &self.host.domain, space, intent.clone());
        let mut engine = engine.unwrap();
        engine.set_sealed_sending(true);
        let mut seat = Seat::new(place, space, engine, Some(intent));
        let d = &mut self.devices[device];
        if d.line.signed_in && space != 0 {
            seat.engine.open_space(clock::now_ms());
        }
        seat.save();
        d.seats.push(seat);
    }

    /// One more device of `person`, which one of the others lets in.
    pub fn add_device(&mut self, person: usize) -> usize {
        let first = self.devices_of(person).is_empty();
        let who = &mut self.people[person].who;
        let key = match first {
            true => copy(&who.device),
            false => {
                who.at = clock::now_ms() / 1000;
                who.add_device()
            }
        };
        let at = self.push_device(person, key);
        self.hand_account(person);
        let others: BTreeSet<usize> = self
            .devices_of(person)
            .iter()
            .filter(|&&d| d != at)
            .flat_map(|&d| self.devices[d].seats.iter().map(|s| s.place))
            .collect();
        self.sit(at, 0, Intent::SignIn);
        for place in others.into_iter().filter(|&p| p != 0) {
            self.sit(at, place, Intent::SignIn);
        }
        at
    }

    /// The person's account goes to their devices that are there, as their app
    /// hands it to its engines.
    fn hand_account(&mut self, person: usize) {
        let who = &self.people[person].who;
        for d in self
            .devices
            .iter_mut()
            .filter(|d| d.person == person && !d.away)
        {
            d.takes(who);
        }
    }

    fn push_device(&mut self, person: usize, key: SigningKey) -> usize {
        let human = &mut self.people[person];
        human.devices_made += 1;
        self.devices.push(Device {
            number: self.devices_made,
            person,
            name: format!("{}{}", human.name, human.devices_made),
            key,
            seats: Vec::new(),
            line: Line::new(),
            away: false,
            run: 0,
            posts: 0,
            requests: BTreeMap::new(),
            refused: BTreeMap::new(),
            largest: 0,
            lately: Default::default(),
        });
        self.devices_made += 1;
        self.devices.len() - 1
    }

    pub fn remove_device(&mut self, device: usize) {
        let mut gone = self.devices.remove(device);
        gone.line.close();
        let left = self.devices_of(gone.person)[0];
        let at = copy(&self.devices[left].key);
        let who = &mut self.people[gone.person].who;
        who.device = at;
        who.at = clock::now_ms() / 1000;
        who.remove(&gone.key.public());
        self.hand_account(gone.person);
    }

    /// The person renews their account on `device` and takes off the others,
    /// or after losing every device comes back on a new one (`None`).
    pub fn change_keys(&mut self, person: usize, device: Option<usize>) {
        let places: BTreeSet<usize> = self
            .devices_of(person)
            .iter()
            .flat_map(|&d| self.devices[d].seats.iter())
            .filter(|s| s.engine.is_member())
            .map(|s| s.place)
            .collect();
        if device.is_none() {
            self.lost_all.extend(&places);
            let left = self.devices.iter().filter(|d| d.person != person);
            let seats: Vec<&Seat> = left.flat_map(|d| &d.seats).collect();
            let has = |place: &&usize| {
                let mut there = seats.iter().filter(|s| s.place == **place);
                there.any(|s| s.is_member() && !super::truth::unnamed(s))
            };
            let lost: Vec<usize> = places.iter().filter(|p| !has(p)).copied().collect();
            self.names_lost.extend(lost);
        }
        let who = &mut self.people[person].who;
        who.at = clock::now_ms() / 1000;
        let Some(device) = device else {
            who.come_back();
            let key = copy(&who.device);
            for mut d in self.devices.extract_if(.., |d| d.person == person) {
                d.line.close();
            }
            let at = self.push_device(person, key);
            self.sit(at, 0, Intent::SignIn);
            for &place in places.iter().filter(|&&p| p != 0) {
                self.sit(at, place, Intent::SignIn);
            }
            return;
        };
        let key = self.devices[device].key.public();
        who.device = copy(&self.devices[device].key);
        let others: Vec<PublicKey> = { who.state.devices().keys() }
            .filter(|k| **k != key)
            .copied()
            .collect();
        who.renew(&others);
        let gone = |d: &mut Device| d.person == person && d.key.public() != key;
        for mut d in self.devices.extract_if(.., gone) {
            d.line.close();
        }
        self.hand_account(person);
    }

    // -- What people do -----------------------------------------------------

    /// Founds the community with the first person's device, and lets the
    /// others in.
    pub async fn found(&mut self, channels: usize) {
        let intent = Intent::Found {
            claim_token: self.host.claim_token.clone().unwrap(),
            name: "The House".into(),
            invite_code: COMMUNITY_CODE.to_vec(),
        };
        self.devices[0].seats.retain(|s| s.place != 0);
        self.sit(0, 0, intent);
        self.until("the community is there", |w| {
            w.devices[0]
                .seats
                .iter()
                .any(|s| s.place == 0 && s.intent.is_none())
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
                    .filter(|s| s.place == 0)
                    .all(|s| s.is_member() && s.engine.text_channels().len() == channels + 1)
            })
        })
        .await;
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
        let d = &mut self.devices[device];
        let before: Vec<Seat> = d.seats.extract_if(.., |s| s.place == place).collect();
        // Space 0's engine is the connection's: with another one, another.
        if place == 0 {
            d.hang_up();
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
        let way = self.approval(device);
        let seat = self.devices[device].online_at(place);
        seat.is_some_and(|seat| match seat.engine.takes_approval(&change) {
            true => seat
                .engine
                .change_approved(change, way, clock::now_ms(), false),
            false => seat.engine.change(change, clock::now_ms()),
        })
    }

    /// The key of the password of whoever uses `device`, as they type it.
    pub fn approval(&self, device: usize) -> SigningKey {
        let person = &self.people[self.devices[device].person].who;
        copy(&person.password)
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
        let kind = if others.len() == 1 {
            pb::SpaceKind::Direct
        } else {
            pb::SpaceKind::Group
        };
        let number = self.devices[device].number;
        if self.starting.contains_key(&number) || !self.devices[device].line.signed_in {
            return;
        }
        let Some(base) = self.devices[device].base() else {
            return;
        };
        self.starting.insert(number, (kind, others, name));
        self.devices[device].seats[base]
            .engine
            .create_space(kind, clock::now_ms());
    }

    fn started(&mut self, device: usize, space: u64) {
        let (number, person) = (self.devices[device].number, self.devices[device].person);
        let Some((kind, others, name)) = self.starting.remove(&number) else {
            return;
        };
        let codes: BTreeMap<usize, Vec<u8>> = others
            .iter()
            .map(|&p| (p, format!("{name}-for-{p}").into_bytes()))
            .collect();
        let place = self.places.len();
        self.tell(format!("{name} is place {place}, space {space}"));
        self.places.push(Place {
            kind,
            space,
            codes: codes.clone(),
            gone: false,
        });
        let invitees = codes
            .iter()
            .map(|(&p, code)| (self.people[p].who.id(), code.clone()))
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
    pub fn crash(&mut self, device: usize, from: Option<BTreeMap<usize, Disk>>) {
        let who = &self.people[self.devices[device].person].who;
        let fresh: Vec<Keys> = self.devices[device]
            .seats
            .iter()
            .map(|_| self.keys(device))
            .collect();
        let domain = self.host.domain.clone();
        let d = &mut self.devices[device];
        let older = from.is_some();
        d.hang_up();
        d.run += 1;
        d.posts = 0;
        for (seat, keys) in d.seats.iter_mut().zip(fresh) {
            let disk = match &from {
                Some(from) => from.get(&seat.place).cloned().or_else(|| seat.disk.clone()),
                None => seat.disk.clone(),
            };
            let Some(disk) = disk else { continue };
            let mut engine = Engine::restore(&disk.state, &domain).unwrap();
            if !engine.is_member()
                && let Some(intent) = &seat.intent
            {
                engine = Engine::in_space(keys, &domain, disk.space, intent.clone()).unwrap();
            } else if let Some(intent) = &seat.intent {
                engine.resume_setup(intent.clone());
            }
            for text in &disk.queued {
                engine.queue_again(text).unwrap();
            }
            engine.set_sealed_sending(true);
            let mut again = Seat::new(seat.place, disk.space, engine, seat.intent.take());
            again.disk = Some(disk);
            again.taken_from_older = older || seat.taken_from_older;
            again.joined_after = seat.joined_after;
            *seat = again;
        }
        d.takes(who);
    }

    pub fn go_away(&mut self, device: usize) {
        let d = &mut self.devices[device];
        d.hang_up();
        d.away = true;
    }

    pub fn come_back(&mut self, device: usize) {
        let who = &self.people[self.devices[device].person].who;
        let d = &mut self.devices[device];
        d.away = false;
        d.line.retry_at = 0;
        d.takes(who);
    }

    pub fn cut(&mut self, device: usize, how: Cut) {
        self.devices[device].line.cut = Some(how);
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
            if !d.line.is_up() && d.line.retry_at <= now && d.base().is_some() {
                moved |= d.connect(&self.net).await;
            }
            for seat in &mut d.seats {
                if seat.again_at.is_some_and(|at| at <= now) {
                    seat.again_at = None;
                    let tries = seat.tries;
                    let place = seat.place;
                    let Some(intent) = seat.intent.clone() else {
                        continue;
                    };
                    d.seats.retain(|s| s.place != place);
                    if place == 0 {
                        d.hang_up();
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
        self.make_accounts().await;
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
            if self.host.is_busy() || self.devices.iter().any(|d| !d.away && d.is_waiting()) {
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
        self.host.set_clock().await;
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

    /// Whoever is new here has an account before their devices sign in.
    async fn make_accounts(&mut self) {
        for person in std::mem::take(&mut self.new_here) {
            let human = &self.people[person];
            let mut tx = self.host.pool.begin().await.unwrap();
            crate::common::store_chain(&mut tx, &human.who.state).await;
            sqlx::query("INSERT INTO home_accounts (name, identity_key) VALUES ($1, $2)")
                .bind(&human.name)
                .bind(human.who.id().to_vec())
                .execute(&mut *tx)
                .await
                .unwrap();
            tx.commit().await.unwrap();
        }
    }

    /// `by` goes by while every machine sleeps, the server's among them.
    pub async fn sleep(&mut self, by: Duration) {
        let awake = Duration::from_secs(3660);
        clock::sleep_through(by.saturating_sub(awake));
        clock::pass(awake.min(by));
        self.host.set_clock().await;
        tokio::time::sleep(Duration::from_millis(10)).await;
        self.run(1_000).await;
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
                d.signed_in();
                for other in d.seats.iter_mut().filter(|s| s.space != 0) {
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
                    && self.host.holds_both(s.space, before, m.id).await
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
                if let Some(unsent) = &unsent {
                    let refused = self
                        .sent
                        .iter_mut()
                        .find(|t| t.reference == unsent.reference);
                    if let Some(sent) = refused {
                        sent.refused = Some(message.clone());
                    }
                }
                // Of a reaction it says no more than why: the oldest one that
                // still waits there.
                if unsent.is_none()
                    && let Some(channel) = channel
                    && message == "You're no longer a member of this community."
                    && let Some(waited) = self.sent.iter_mut().find(|t| {
                        t.device == number
                            && t.place == place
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
                    "{name} is told in {place:?} {channel:?}: {message}"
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
                    || (place != 0 && message.starts_with("This invite doesn't exist"));
                self.tell(format!("{name} isn't let into {place:?}: {message}"));
                let s = &mut self.devices[i].seats[seat];
                if message.contains("put back to a backup") {
                    s.again_at = Some(now + 60_000);
                } else if again && s.tries < 8 && matches!(s.intent, Some(Intent::Join { .. })) {
                    s.tries += 1;
                    s.again_at = Some(now + 500 + (number * 379) % 1_500);
                }
            }
            // Theirs is the newest already: only the story goes on with it.
            Event::OwnAccount { .. } | Event::AccountMoved { .. } => {}
            Event::ConnectAgain => {
                self.tell(format!("{name} hands in its account's steps"));
                self.devices[i].hang_up();
            }
            Event::TakenOff { .. } => {
                self.tell(format!("{name} is told it no longer counts"));
            }
            Event::AccountParted { who } => {
                self.wrong
                    .push(format!("{name} holds another account of {who:?}"));
            }
            Event::SpaceCreated { space } => {
                self.started(i, space);
            }
            Event::SpaceRefused { message } => {
                self.starting.remove(&number);
                self.tell(format!("{name} can't start a conversation: {message}"));
            }
            Event::UploadReady {
                handle,
                blob,
                token,
                ..
            } => {
                self.upload(i, handle, blob, token).await;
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

    async fn upload(&mut self, i: usize, handle: u64, blob: Vec<u8>, token: String) {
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
            .put(format!("http://{}/v1/media/{name}", self.net.host))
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
            let l = &d.line;
            out += &format!(
                " line up {} in {} unanswered {:?}",
                l.is_up(),
                l.signed_in,
                l.unanswered
            );
            out += &format!(" refused {:?}\n", d.refused);
        }
        out
    }
}

pub fn reference_of(seat: &Seat, channel: u64, id: u64) -> Reference {
    let found = seat
        .rows
        .iter()
        .find(|((c, _), row)| *c == channel && row.id == id);
    found.map_or([0; 16], |((_, reference), _)| *reference)
}
