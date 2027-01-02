//! A call of several devices with nothing between them but a server made here,
//! which loses, doubles, delays, reorders and plays back what they send. What
//! counts is what can be heard: whether the frames one sends open with the keys
//! another holds. The demand: whoever is connected and may hears everyone honest
//! within 5 seconds after the trouble ends, and nobody is told what isn't so.

use std::sync::Mutex;
use std::sync::atomic::{AtomicU64, Ordering};

use super::*;
use moose_core::keys::Purpose;

const HERE: Place = Place {
    community: [3; 32],
    channel: 9,
};
const TICK: u64 = 20;
/// What has to be right again so long after the trouble.
const RIGHT_AGAIN: u64 = 5_000;

/// Chance that can be had again.
struct Chance(u64);

impl Chance {
    fn next(&mut self) -> u64 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        self.0 >> 8
    }

    fn below(&mut self, n: usize) -> usize {
        (self.next() % n as u64) as usize
    }

    fn of_100(&mut self, n: u64) -> bool {
        self.next() % 100 < n
    }
}

struct One {
    key: SigningKey,
    party: Party,
    keys: CallKeys,
    /// It has its connection to LiveKit.
    in_room: bool,
    /// And to the server.
    connected: bool,
    asleep: bool,
    /// Since when, and whether its connection broke off meanwhile.
    slept: u64,
    dropped: bool,
    /// Until when it fetches entries of the log that there aren't.
    fetches: u64,
    /// When it was last told that it can't hear each.
    told_at: BTreeMap<PublicKey, u64>,
    /// Since when it has seen the room without a break.
    sees: u64,
    honest: bool,
    /// How many entries of the log it holds.
    log: u64,
    /// How far its clock is ahead.
    ahead: u64,
    /// How often it started again.
    starts: usize,
    /// LiveKit's keyring: the slots of each device it hears, and its own.
    ring: BTreeMap<(PublicKey, u8), [u8; 16]>,
    sends: Option<(u8, [u8; 16])>,
    /// Every key it could ever open frames by, and whose it is.
    ever: BTreeSet<(PublicKey, [u8; 16])>,
    /// Every key it sent frames by, with when first.
    sent: Vec<([u8; 16], u64)>,
    /// Since when it can't open what each sends, or since when it can again.
    blind: BTreeMap<PublicKey, u64>,
    messages: usize,
    bytes: usize,
    /// When its line is free again, up and down.
    line: [u64; 2],
}

/// Something on its way.
#[allow(clippy::large_enum_variant)]
enum Letter {
    /// A request, to the server.
    Asked(usize, Vec<(PublicKey, pb::CallKeyMessage)>),
    /// Its answer.
    Took(usize, Vec<PublicKey>, u64),
    Sent(Party, PublicKey, pb::CallKeyMessage),
}

/// What happens to letters, in chances of 100.
#[derive(Clone, Copy, Default)]
struct Trouble {
    lost: u64,
    doubled: u64,
    /// How often something from before comes once more.
    replayed: u64,
    /// How much longer each may take, so that later ones overtake it.
    late: u64,
}

struct Net {
    now: u64,
    all: Vec<One>,
    /// Who may be in the call, as every log says that is up to date.
    allowed: BTreeMap<PublicKey, PublicKey>,
    /// Those of the log before the newest entry.
    allowed_before: BTreeMap<PublicKey, PublicKey>,
    newest: u64,
    letters: Vec<(u64, Letter)>,
    /// All that was ever passed on.
    seen: Vec<(Party, PublicKey, pb::CallKeyMessage)>,
    trouble: Trouble,
    chance: Chance,
    /// Milliseconds each way.
    delay: u64,
    /// What a device's line carries, in bits a millisecond.
    width: Option<u64>,
    /// LiveKit lists these to everybody, whether or not they are there.
    ghosts: BTreeSet<PublicKey>,
    /// What the server still passes on: of a device to one, of a member's to one,
    /// and of theirs in all.
    of_one: BTreeMap<(PublicKey, PublicKey), f64>,
    to_one: BTreeMap<(PublicKey, PublicKey), f64>,
    to_all: BTreeMap<PublicKey, f64>,
    refilled: u64,
    /// Whose boxes for whom the server keeps back, and those.
    kept: Option<(PublicKey, PublicKey, Vec<pb::CallKeyBox>)>,
    /// Whose boxes for whom it takes out of every message.
    cut: Option<(PublicKey, PublicKey)>,
    /// What went between any two, and when, in a few words.
    went: Vec<(u64, PublicKey, PublicKey, String)>,
    /// The gaps each honest one had in what it hears of each other.
    gaps: BTreeMap<(usize, usize), u64>,
}

fn hash(at: u64) -> Hash {
    [at as u8; 32]
}

impl Net {
    fn of(n: usize) -> Self {
        Self::seeded(n, 77)
    }

    fn seeded(n: usize, seed: u64) -> Self {
        let mut net = Self {
            now: 1_000_000,
            all: vec![],
            allowed: BTreeMap::new(),
            allowed_before: BTreeMap::new(),
            newest: 0,
            letters: vec![],
            seen: vec![],
            trouble: Trouble::default(),
            chance: Chance(seed * 0x9E37_79B9 + 1),
            delay: 40,
            width: None,
            ghosts: BTreeSet::new(),
            of_one: BTreeMap::new(),
            to_one: BTreeMap::new(),
            to_all: BTreeMap::new(),
            refilled: 0,
            kept: None,
            cut: None,
            went: vec![],
            gaps: BTreeMap::new(),
        };
        for _ in 0..n {
            let identity = net.member();
            net.comes(identity);
        }
        net
    }

    /// A key that the seed settles, as devices are gone through in their order.
    fn key(&mut self) -> SigningKey {
        let mut seed = [0; 32];
        (seed.iter_mut()).for_each(|b| *b = self.chance.next() as u8);
        SigningKey::from_seed(&seed)
    }

    fn member(&mut self) -> PublicKey {
        self.key().public()
    }

    /// Another member's device comes.
    fn another(&mut self) -> usize {
        let identity = self.member();
        self.comes(identity)
    }

    fn comes(&mut self, identity: PublicKey) -> usize {
        let key = self.key();
        let party = Party {
            identity,
            device: key.public(),
        };
        self.allowed.insert(party.device, identity);
        self.all.push(One {
            keys: CallKeys::new(party, HERE),
            key,
            party,
            in_room: true,
            connected: true,
            asleep: false,
            slept: 0,
            dropped: false,
            told_at: BTreeMap::new(),
            fetches: 0,
            sees: self.now,
            honest: true,
            log: self.newest,
            ahead: 0,
            starts: 0,
            ring: BTreeMap::new(),
            sends: None,
            ever: BTreeSet::new(),
            sent: vec![],
            blind: BTreeMap::new(),
            messages: 0,
            bytes: 0,
            line: [0; 2],
        });
        self.look();
        self.all.len() - 1
    }

    /// It starts its app again: nothing it had is left.
    fn starts_again(&mut self, i: usize) {
        let one = &mut self.all[i];
        one.keys = CallKeys::new(one.party, HERE);
        (one.ring, one.sends) = (BTreeMap::new(), None);
        one.blind.clear();
        (one.in_room, one.connected, one.asleep) = (true, true, false);
        one.sees = self.now;
        self.look();
    }

    fn device(&self, i: usize) -> PublicKey {
        self.all[i].party.device
    }

    fn clock(&self, i: usize) -> u64 {
        self.now + self.all[i].ahead
    }

    fn at(&self, device: &PublicKey) -> Option<usize> {
        self.all.iter().position(|one| one.party.device == *device)
    }

    fn room(&self) -> BTreeSet<PublicKey> {
        let there = self.all.iter().filter(|one| one.in_room);
        let there = there.map(|one| one.party.device);
        there.chain(self.ghosts.iter().copied()).collect()
    }

    fn step(&mut self, i: usize) {
        if self.all[i].asleep {
            return;
        }
        let me = self.device(i);
        let mut room = self.room();
        room.remove(&me);
        if !self.all[i].in_room {
            // LiveKit's app part takes everybody for gone then.
            room.clear();
        }
        let (now, real) = (self.clock(i), self.now);
        let one = &mut self.all[i];
        let current = one.log == self.newest;
        let fetches = self.now < one.fetches;
        let allowed = if current {
            &self.allowed
        } else {
            &self.allowed_before
        };
        let log = one.log;
        one.keys.step(&Around {
            now,
            allowed,
            room: &room,
            in_room: one.in_room,
            connected: one.connected,
            current: current && !fetches,
            log: &|at| (at <= log).then(|| hash(at)),
            head: (log, hash(log)),
            device: &one.key,
        });
        for put in std::mem::take(&mut one.keys.puts) {
            if put.device == me {
                one.sends = Some((put.slot, put.key));
            } else {
                one.ring.insert((put.device, put.slot), put.key);
                one.ever.insert((put.device, put.key));
            }
        }
        if let Some((_, key)) = one.sends
            && one.sent.last().is_none_or(|(last, _)| *last != key)
        {
            one.sent.push((key, real));
        }
        let lacks = std::mem::take(&mut one.keys.lacks);
        let out = std::mem::take(&mut one.keys.out);
        if !out.is_empty() {
            assert!(one.connected && one.in_room);
            one.messages += out.len();
            let bytes: usize = out.values().map(|m| m.encoded_len() + 50).sum();
            one.bytes += bytes;
            let at = self.line(i, 0, bytes) + self.delay;
            self.letters
                .push((at, Letter::Asked(i, out.into_iter().collect())));
        }
        if lacks && self.all[i].log == self.newest {
            self.all[i].fetches = self.now + 4 * self.delay;
        }
        if lacks && self.all[i].connected && self.all[i].log < self.newest {
            // It fetches what it lacks, and that is there at once.
            self.all[i].log = self.newest;
            self.step(i);
        }
    }

    /// When `bytes` are through the line of `i`, one way.
    fn line(&mut self, i: usize, way: usize, bytes: usize) -> u64 {
        let takes = self.width.map_or(0, |width| bytes as u64 * 8 / width);
        let free = &mut self.all[i].line[way];
        *free = (*free).max(self.now) + takes;
        *free
    }

    /// The server gets a request of `from`: the limits are those it has.
    fn asked(&mut self, i: usize, messages: Vec<(PublicKey, pb::CallKeyMessage)>) {
        let from = self.all[i].party;
        let mut later = vec![];
        for (to, message) in messages {
            assert!(message.encoded_len() <= call_keys::MESSAGE_MOST);
            match self.takes(from, to) {
                true => self.passes(from, to, message),
                false => later.push(to),
            }
        }
        let at = self.now + self.delay;
        self.letters.push((at, Letter::Took(i, later, 1_000)));
    }

    /// Whether the server still passes something of `from` on to `to`.
    fn takes(&mut self, from: Party, to: PublicKey) -> bool {
        let mut left = [
            self.of_one.entry((from.device, to)).or_insert(20.0),
            self.to_one.entry((from.identity, to)).or_insert(80.0),
            self.to_all.entry(from.identity).or_insert(2_000.0),
        ];
        let takes = left.iter().all(|left| **left >= 1.0);
        if takes {
            left.iter_mut().for_each(|left| **left -= 1.0);
        }
        takes
    }

    fn note(&mut self, what: &str, from: Party, to: PublicKey, m: &pb::CallKeyMessage) {
        let ask = m
            .ask
            .as_ref()
            .map(|a| pb::CallAsk::decode(a.body.as_slice()).unwrap().number);
        let boxes: Vec<_> = m.boxes.iter().map(|b| (b.ask, b.number)).collect();
        let setup = m.setup.is_some();
        let said = format!(
            "{what} ask {ask:?} setup {setup} boxes {boxes:?} {}",
            m.confirmed.len()
        );
        self.went.push((self.now, from.device, to, said));
    }

    fn passes(&mut self, from: Party, to: PublicKey, mut message: pb::CallKeyMessage) {
        let trouble = self.trouble;
        if self.cut == Some((from.device, to)) {
            message.boxes.clear();
        }
        self.note("passed", from, to, &message);
        if let Some((of, whom, kept)) = &mut self.kept
            && (*of, *whom) == (from.device, to)
            && message.setup.is_none()
        {
            kept.extend(message.boxes);
            return;
        }
        self.seen.push((from, to, message.clone()));
        if self.chance.of_100(trouble.replayed) {
            let (from, to, message) = self.seen[self.chance.below(self.seen.len())].clone();
            self.post(from, to, message);
        }
        if self.chance.of_100(trouble.doubled) {
            self.post(from, to, message.clone());
        }
        if !self.chance.of_100(trouble.lost) {
            self.post(from, to, message);
        }
    }

    fn post(&mut self, from: Party, to: PublicKey, message: pb::CallKeyMessage) {
        let Some(i) = self.at(&to) else { return };
        let at = self.line(i, 1, message.encoded_len() + 100);
        let late = self.chance.next() % (self.trouble.late + 1);
        let letter = Letter::Sent(from, to, message);
        self.letters.push((at + self.delay + late, letter));
    }

    fn look(&mut self) {
        (0..self.all.len()).for_each(|i| self.step(i));
    }

    fn pass(&mut self, ms: u64) {
        self.pass_with(ms, |_| {});
    }

    /// Lets `ms` pass, looking at each device whenever it wants to be, and doing
    /// `each` at every moment.
    fn pass_with(&mut self, ms: u64, mut each: impl FnMut(&mut Self)) {
        let until = self.now + ms;
        while self.now < until {
            self.now += TICK;
            if self.now >= self.refilled + 1_000 {
                self.refilled = self.now;
                let more = |n: &mut f64, each: f64, most: f64| *n = (*n + each).min(most);
                self.of_one.values_mut().for_each(|n| more(n, 2.0, 20.0));
                self.to_one.values_mut().for_each(|n| more(n, 4.0, 80.0));
                (self.to_all.values_mut()).for_each(|n| more(n, 200.0, 2_000.0));
            }
            each(self);
            let (mut due, later) = (std::mem::take(&mut self.letters).into_iter())
                .partition::<Vec<_>, _>(|(at, _)| *at <= self.now);
            self.letters = later;
            due.sort_by_key(|(at, _)| *at);
            let mut woken = BTreeSet::new();
            for (_, letter) in due {
                let to = match &letter {
                    Letter::Asked(..) => None,
                    Letter::Took(i, ..) => Some(*i),
                    Letter::Sent(_, to, _) => self.at(to),
                };
                if to.is_some_and(|i| self.all[i].asleep && self.all[i].connected) {
                    // Its connection keeps it for when it wakes.
                    self.letters.push((self.now + TICK, letter));
                    continue;
                }
                match letter {
                    Letter::Asked(i, messages) => {
                        if self.all[i].connected {
                            self.asked(i, messages);
                        }
                    }
                    Letter::Took(i, later, wait) => {
                        if self.all[i].connected {
                            let now = self.clock(i);
                            self.all[i].keys.passed_on(&later, wait, now);
                            woken.insert(i);
                        }
                    }
                    Letter::Sent(from, to, message) => {
                        self.note("got", from, to, &message);
                        let i = self.at(&to).expect("posted to one of these");
                        if self.all[i].connected {
                            let now = self.clock(i);
                            self.all[i].keys.got(from, message, now);
                            woken.insert(i);
                        }
                    }
                }
            }
            self.listen();
            for i in 0..self.all.len() {
                let wakes = self.all[i].keys.wakes.is_some_and(|t| t <= self.clock(i));
                if wakes || woken.contains(&i) {
                    self.step(i);
                }
            }
            self.holds_true();
        }
    }

    /// Whether `listener` can open what `sender` sends now.
    fn hears(&self, listener: usize, sender: usize) -> bool {
        let Some((slot, key)) = self.all[sender].sends else {
            return false;
        };
        self.all[listener].ring.get(&(self.device(sender), slot)) == Some(&key)
    }

    /// Everybody's app opens what comes, and notices where it can't for a second.
    fn listen(&mut self) {
        for i in 0..self.all.len() {
            for k in 0..self.all.len() {
                let comes = self.all[k].in_room && self.all[i].in_room && i != k;
                if !comes || self.all[k].asleep || self.all[i].asleep {
                    continue;
                }
                let (hears, sender) = (self.hears(i, k), self.device(k));
                if !hears && self.all[i].honest && self.all[k].honest {
                    *self.gaps.entry((i, k)).or_default() += TICK;
                }
                let clock = self.clock(i);
                let me = self.device(i);
                let kept = (self.kept.as_ref()).map(|(of, whom, _)| (*of, *whom));
                if [kept, self.cut].contains(&Some((sender, me))) {
                    // LiveKit's server keeps their frames back too.
                    continue;
                }
                let one = &mut self.all[i];
                match (hears, one.blind.get(&sender).copied()) {
                    (false, None) => {
                        one.blind.insert(sender, self.now);
                    }
                    (false, Some(since)) if (self.now - since) % 1_000 == 980 => {
                        one.keys.blind_to(&sender, true, clock);
                    }
                    (true, Some(_)) => {
                        one.blind.remove(&sender);
                        one.keys.blind_to(&sender, false, clock);
                    }
                    _ => {}
                }
            }
        }
    }

    /// What has to be so at every moment, whatever happens.
    fn holds_true(&mut self) {
        let now = self.now;
        for one in &mut self.all {
            let told = one.keys.told.iter().flatten().filter(|p| p.unheard);
            one.told_at.extend(told.map(|p| (p.device, now)));
        }
        for (i, one) in self.all.iter().enumerate().filter(|(_, one)| one.honest) {
            if one.asleep {
                continue;
            }
            let Some((_, key)) = one.sends else { continue };
            // Whoever my log doesn't let in can't open what I send.
            if one.log == self.newest {
                for other in &self.all {
                    let has = other.ever.contains(&(one.party.device, key));
                    let may = self.allowed.contains_key(&other.party.device);
                    assert!(may || !has, "{i} is heard by one who may not");
                }
            }
            let in_it = self.allowed.contains_key(&one.party.device);
            for person in one.keys.told.iter().flatten() {
                let k = self.at(&person.device).expect("one of these");
                // What it heard at the last look; the app notices it then.
                let noticed = !one.blind.contains_key(&person.device);
                let sends = self.all[k].in_room && !self.all[k].asleep && one.in_room;
                let hears = self.all[k].honest && sends && noticed && self.hears(i, k);
                assert!(
                    !person.unheard || !hears,
                    "{i} is told it can't hear {k}, and it can"
                );
                // And it is told where it can't, but for the moment after each
                // new key, which may be the one that opens.
                let since = one.blind.get(&person.device).copied();
                let since = since.map(|t| t.max(one.sees).max(self.all[k].sees));
                let long = since.is_some_and(|t| self.now >= t + UNHEARD_MS + 2_000);
                let told = one.told_at.get(&person.device);
                let told = told.is_some_and(|t| self.now < t + 1_500);
                let may = self.allowed.contains_key(&person.device);
                let fair = self.all[k].honest && sends && may && in_it;
                assert!(
                    told || person.shut_out || !fair || !long,
                    "{i} can't hear {k}, and isn't told: {}",
                    self.between(i, k)
                );
                assert!(!person.shut_out || !may, "{k} may be here");
            }
        }
    }

    fn honest(&self) -> Vec<usize> {
        let there = |one: &One| one.honest && one.connected && one.in_room && !one.asleep;
        let may = |one: &One| self.allowed.contains_key(&one.party.device);
        let all = self.all.iter().enumerate();
        all.filter(|(_, one)| there(one) && may(one))
            .map(|(i, _)| i)
            .collect()
    }

    /// The first two of these of whom one doesn't hear the other.
    fn deaf(&self, who: &[usize]) -> Option<(usize, usize)> {
        let pairs = who.iter().flat_map(|a| who.iter().map(move |b| (*a, *b)));
        pairs
            .filter(|(a, b)| a != b)
            .find(|(a, b)| !self.hears(*a, *b))
    }

    /// How it stands between two, for whoever has to find out why.
    fn between(&self, listener: usize, sender: usize) -> String {
        let (l, g) = (&self.all[listener], &self.all[sender]);
        let (at_l, at_g) = (l.party.device, g.party.device);
        let heard = l.keys.heard.get(&at_g).map(|h| {
            let open = h.open.as_ref().map(|o| (o.asked.number, o.again.times));
            let keys: Vec<_> = h.keys.keys().collect();
            let hearing = h.hearing.as_ref().map(|h| h.ask);
            format!(
                "asks {open:?} from {} on, hears by {hearing:?} keys {keys:?}",
                h.ask_at
            )
        });
        let to = g.keys.listeners.get(&at_l).map(|t| {
            let said = t
                .newest
                .said
                .as_ref()
                .map(|s| (&s.content, s.confirmed, s.again.times));
            format!(
                "answered {} says {said:?} holds {:?}",
                t.newest.giving.ask,
                t.holds()
            )
        });
        let own = g
            .keys
            .own
            .as_ref()
            .map(|o| (o.key.number, o.holders.contains_key(&at_l)));
        let next = g
            .keys
            .next
            .as_ref()
            .map(|o| (o.key.number, o.holders.contains_key(&at_l)));
        let pair =
            |a: &PublicKey, b: &PublicKey| (*a, *b) == (at_l, at_g) || (*b, *a) == (at_l, at_g);
        let went = self
            .went
            .iter()
            .rev()
            .filter(|(_, a, b, _)| pair(a, b))
            .take(30);
        for (at, from, _, what) in went {
            println!(
                "{at} {} {what}",
                if *from == at_l {
                    "to sender"
                } else {
                    "to listener"
                }
            );
        }
        format!(
            "at {}: listener {heard:?}; sender {to:?}, own {own:?}, next {next:?}, asked {:?}, waits {:?}, held back {:?}, answers {:?}, comes {:?}, sending {}/{}, line {:?} answered {} open {} changes {}, {:?}",
            self.now,
            g.keys.asked.get(&at_l),
            g.keys.asks.get(&at_l).map(|(a, _)| a.number),
            g.keys.held_back.get(&at_l),
            g.keys.answers.get(&at_l).map(|p| p.full_at),
            g.keys.comes.get(&l.party.identity).map(|p| p.full_at),
            l.keys.sending.len(),
            g.keys.sending.len(),
            l.keys.line,
            l.keys.answered,
            l.keys.asks_open(),
            g.keys.changes.full_at,
            [l, g].map(|one| (
                one.keys.wakes,
                one.asleep,
                one.connected,
                one.in_room,
                one.log,
                one.keys.connected,
                one.keys.in_room,
                one.keys.held_back.len()
            ))
        )
    }

    /// How long until all of these hear each other.
    fn agree_within(&mut self, who: &[usize], most: u64) -> u64 {
        let from = self.now;
        while let Some((a, b)) = self.deaf(who) {
            let late = self.now >= from + most;
            assert!(
                !late,
                "{a} doesn't hear {b} within {most} ms: {}",
                self.between(a, b)
            );
            self.pass(TICK);
        }
        self.now - from
    }

    /// The trouble is over: all is right in time, and stays so.
    fn is_right_again(&mut self, what: &str) -> u64 {
        self.trouble = Trouble::default();
        let who = self.honest();
        let took = self.agree_within(&who, RIGHT_AGAIN);
        self.pass(RIGHT_AGAIN - took);
        self.pass_with(RIGHT_AGAIN, |net| {
            assert_eq!(net.deaf(&who), None, "{what}: a gap once it was right");
        });
        for &i in &who {
            for person in self.all[i].keys.told.iter().flatten() {
                let k = self.at(&person.device).unwrap();
                let said = person.unheard || person.unhearing;
                assert!(!said || !who.contains(&k), "{what}: {i} is told of {k}");
            }
        }
        took
    }

    /// Takes the right from these: everybody whose connection stands hears of it.
    fn shut_out(&mut self, who: &[usize]) {
        self.allowed_before = self.allowed.clone();
        self.newest += 1;
        for &i in who {
            let device = self.device(i);
            self.allowed.remove(&device);
        }
        let newest = self.newest;
        for one in self
            .all
            .iter_mut()
            .filter(|one| one.connected && !one.asleep)
        {
            one.log = newest;
        }
        self.look();
    }

    fn connects(&mut self, i: usize, is: bool) {
        let one = &mut self.all[i];
        one.connected = is;
        if !is {
            one.dropped |= one.asleep;
            // What was on its way goes with the connection.
            let me = one.party.device;
            self.letters.retain(|(_, letter)| match letter {
                Letter::Asked(from, _) => *from != i,
                Letter::Took(to, ..) => *to != i,
                Letter::Sent(_, to, _) => *to != me,
            });
        } else if !one.asleep {
            one.log = self.newest;
        }
        self.step(i);
    }

    /// It has its connection to LiveKit from now on, or hasn't.
    fn sees(&mut self, i: usize, is: bool) {
        if self.all[i].in_room != is {
            (self.all[i].in_room, self.all[i].sees) = (is, self.now);
        }
        self.look();
    }

    fn sleeps(&mut self, i: usize, is: bool) {
        if is == self.all[i].asleep {
            return;
        }
        self.all[i].asleep = is;
        if is {
            (self.all[i].slept, self.all[i].dropped) = (self.now, false);
            return;
        }
        let now = self.clock(i);
        self.all[i].blind.clear();
        self.all[i].keys.slept(now);
        self.all[i].sees = self.now;
        let connected = self.all[i].connected;
        if self.all[i].dropped || self.now > self.all[i].slept + 30_000 {
            self.connects(i, false);
        }
        self.connects(i, connected);
    }
}

#[test]
fn whoever_comes_is_heard_soon_and_hears_nothing_from_before() {
    let mut net = Net::of(3);
    println!("three at once: {} ms", net.agree_within(&[0, 1, 2], 1_000));
    net.pass(20_000);
    let (came, asks) = (net.now, net.seen.len());
    let new = net.another();
    println!("one more: {} ms", net.agree_within(&[0, 1, 2, new], 3_000));
    net.pass(5_000);
    // One ask each way, and no second one because each sees the other come.
    let seen = net.seen[asks..].iter();
    let asks = seen.filter(|(_, _, m)| m.ask.is_some()).count();
    assert_eq!(asks, 6);
    for i in 0..3 {
        for (key, first) in &net.all[i].sent {
            let has = net.all[new].ever.contains(&(net.device(i), *key));
            assert!(!has || *first >= came, "a key from before it came");
        }
    }
    net.is_right_again("one more");
}

#[test]
fn nobody_misses_anything_as_others_come_and_go() {
    let mut net = Net::of(3);
    net.delay = 100;
    let ours = [0, 1, 2];
    net.agree_within(&ours, 2_000);
    for _ in 0..4 {
        let i = net.another();
        net.pass_with(16_000, |net| assert_eq!(net.deaf(&ours), None));
        net.sees(i, false);
        net.pass_with(16_000, |net| assert_eq!(net.deaf(&ours), None));
        let left = net.device(i);
        for k in ours {
            let (_, key) = net.all[k].sends.unwrap();
            assert!(!net.all[i].ever.contains(&(net.device(k), key)));
            let kept = net.all[k].keys.heard.contains_key(&left);
            assert!(!kept, "its keys are dropped");
        }
    }
    // Nor as keys and pair keys are renewed.
    let keys = net.all[0].sent.len();
    net.pass_with(1_300_000, |net| assert_eq!(net.deaf(&ours), None));
    assert!(net.all[0].sent.len() >= keys + 4);
}

#[test]
fn nothing_more_goes_to_whoever_loses_the_right() {
    // With all well, with a change under way, as they come in, and with them or
    // others without their connection.
    for case in 0..5 {
        let mut net = Net::of(4);
        if case != 2 {
            net.agree_within(&[0, 1, 2, 3], 4_000);
            net.pass(5_000);
        }
        match case {
            1 => {
                net.another();
                net.pass(160);
                assert!(net.all[0].keys.next.is_some(), "a next key is given out");
            }
            2 => net.pass(60),
            3 => net.connects(3, false),
            4 => net.connects(2, false),
            _ => {}
        }
        // `holds_true` looks at every frame from here on.
        net.shut_out(&[3]);
        net.pass(3_000);
        net.connects(2, true);
        net.connects(3, true);
        net.is_right_again("the right lost");
        for i in 0..3 {
            let told = net.all[i].keys.told.as_ref().unwrap();
            let out = told.iter().find(|p| p.device == net.device(3)).unwrap();
            assert!(out.shut_out && !out.unheard && !out.unhearing);
        }
        // Nor does anybody still open what they send.
        let theirs = net.device(3);
        for i in 0..3 {
            let sent = &net.all[3].sent;
            let live = |((of, _), key): (&(PublicKey, u8), &[u8; 16])| {
                *of == theirs && sent.iter().any(|(k, _)| k == key)
            };
            assert!(
                !net.all[i].ring.iter().any(live),
                "{i} opens what they send"
            );
        }
    }
}

#[test]
fn one_member_takes_the_sound_from_nobody_for_each_device_they_have() {
    let mut net = Net::of(4);
    let bad = net.member();
    let theirs: Vec<usize> = (0..20).map(|_| net.comes(bad)).collect();
    theirs.iter().for_each(|&i| net.all[i].honest = false);
    net.pass(60_000);
    net.gaps.clear();
    let keys = net.all[0].sent.len();
    for &i in &theirs {
        net.shut_out(&[i]);
        net.pass(1_000);
    }
    let gap = net.gaps.values().max().copied().unwrap_or_default();
    let keys = net.all[0].sent.len() - keys;
    println!("20 devices taken off one by one: {gap} ms in all for one, {keys} keys");
    // The first takes the key from them all; then each has it for as often as
    // one member's devices may come in.
    assert!(gap <= 1_500 && keys <= 10);
    net.is_right_again("devices taken off");

    // Each time all stop at once, so members who do it one after another add up.
    let mut net = Net::of(4);
    let mut all = vec![];
    for _ in 0..6 {
        let bad = net.member();
        all.extend((0..10).map(|_| net.comes(bad)));
    }
    all.iter().for_each(|&i| net.all[i].honest = false);
    net.pass(60_000);
    net.gaps.clear();
    for i in all {
        net.shut_out(&[i]);
        net.pass(1_000);
    }
    let gap = net.gaps.values().max().copied().unwrap_or_default();
    println!("10 devices of each of six taken off one by one: {gap} ms in all for one");
    net.is_right_again("devices of six taken off");
}

#[test]
fn a_lost_box_is_said_again() {
    let mut net = Net::of(6);
    net.agree_within(&[0, 1, 2, 3, 4, 5], 4_000);
    net.pass(5_000);
    // It changes its key and its connection dies with the boxes on their way,
    // while LiveKit goes on.
    net.shut_out(&[5]);
    net.letters
        .retain(|(_, letter)| !matches!(letter, Letter::Sent(..)));
    net.connects(0, false);
    net.pass(700);
    net.connects(0, true);
    println!("boxes lost: {} ms", net.is_right_again("boxes lost"));
    // The server passes on nothing at all while a new one comes, and as the keys
    // are renewed.
    net.trouble.lost = 100;
    net.another();
    net.pass(8_000);
    println!("all lost: {} ms", net.is_right_again("all lost"));
    net.trouble.lost = 100;
    net.pass(RENEW_MS + RENEW_WITHIN_MS);
    println!("renewal lost: {} ms", net.is_right_again("renewal lost"));
}

#[test]
fn whoever_was_asleep_or_away_hears_soon() {
    let mut net = Net::of(3);
    let ours = [0, 1, 2];
    net.agree_within(&ours, 4_000);
    // Asleep as another comes, for longer each time.
    for asleep in [3_000, 29_000, 61_000, 400_000] {
        net.sleeps(0, true);
        net.another();
        net.pass(asleep);
        net.sleeps(0, false);
        println!("{asleep} ms asleep: {} ms", net.is_right_again("asleep"));
    }
    for away in [900, 12_000, 70_000, 700_000] {
        net.connects(1, false);
        net.pass(away);
        net.connects(1, true);
        println!("{away} ms away: {} ms", net.is_right_again("away"));
        net.starts_again(2);
        println!("started again: {} ms", net.is_right_again("started again"));
    }
}

#[test]
fn a_lost_connection_to_livekit_is_nobody_leaving() {
    let mut net = Net::of(3);
    net.agree_within(&[0, 1, 2], 4_000);
    net.pass(5_000);
    let keys = net.all[0].sent.len();
    net.sees(0, false);
    net.pass(LEFT_GRACE_MS + 3_000);
    assert_eq!(net.all[0].sent.len(), keys, "it changed its key for nobody");
    net.sees(0, true);
    net.is_right_again("LiveKit gone");
    // Nor for one who was gone before that, and is back a while after it: it
    // couldn't see since when.
    let keys = net.all[0].sent.len();
    net.sees(1, false);
    net.pass(5_000);
    net.sees(0, false);
    net.pass(8_000);
    net.sees(0, true);
    net.pass(LEFT_GRACE_MS - 1_000);
    net.sees(1, true);
    net.pass(3_000);
    assert_eq!(net.all[0].sent.len(), keys, "it changed its key too soon");
    net.is_right_again("both gone");
}

#[test]
fn keys_lapse_where_the_room_goes_on_listing_somebody() {
    let mut net = Net::of(2);
    net.agree_within(&[0, 1], 1_000);
    net.pass(5_000);
    // It left, and LiveKit's server says that it is there still.
    let gone = net.device(1);
    net.ghosts.insert(gone);
    (net.all[1].in_room, net.all[1].connected, net.all[1].asleep) = (false, false, true);
    let key = net.all[1].sends.unwrap();
    net.pass(EXPIRE_MS + 1_000);
    let ring = &net.all[0].ring;
    assert_ne!(ring.get(&(gone, key.0)), Some(&key.1));
    let told = net.all[0].keys.told.as_ref().unwrap()[0];
    assert!(told.unheard && told.unhearing);
}

/// One of these sends whatever a member's app can.
fn mischief(net: &mut Net, i: usize) {
    let party = net.all[i].party;
    let honest = net.honest();
    if honest.is_empty() {
        return;
    }
    let to = honest[net.chance.below(honest.len())];
    let to = net.device(to);
    let of_mine = |s: &&(Party, PublicKey, pb::CallKeyMessage)| s.0 == party || s.1 == party.device;
    let known: Vec<_> = net
        .seen
        .iter()
        .rev()
        .take(20_000)
        .filter(of_mine)
        .take(60)
        .cloned()
        .collect();
    if known.is_empty() {
        return;
    }
    let (_, _, mut message) = known[net.chance.below(known.len())].clone();
    let odd = net.chance.next();
    match net.chance.below(9) {
        // A field of an ask of anybody's, signed as its own.
        0 | 1 => {
            let made = |m: &pb::CallKeyMessage| m.ask.clone();
            let Some(signed) = made(&message).or_else(|| known.iter().find_map(|k| made(&k.2)))
            else {
                return;
            };
            let mut ask = pb::CallAsk::decode(signed.body.as_slice()).unwrap();
            ask.listener = party.identity.to_vec();
            ask.listener_device = party.device.to_vec();
            ask.giver_device = to.to_vec();
            ask.giver = net.allowed[&to].to_vec();
            match odd % 7 {
                0 => ask.stay = vec![odd as u8; 16],
                1 => ask.number = u64::MAX - odd % 3,
                2 => ask.head = odd,
                3 => ask.head_hash = vec![7; 32],
                4 => ask.public_key = vec![odd as u8; ask.public_key.len()],
                5 => ask.channel = odd,
                _ => ask.number = net.now + odd % 1_000,
            }
            let key = &net.all[i].key;
            message.ask = Some(key.sign(Purpose::CallAsk, ask.encode_to_vec()));
        }
        // A setup with something changed.
        2 => {
            let Some(signed) = known.iter().find_map(|k| k.2.setup.clone()) else {
                return;
            };
            let mut setup = pb::CallSetup::decode(signed.body.as_slice()).unwrap();
            match odd % 4 {
                0 => setup.number = u64::MAX,
                1 => setup.ask = vec![1; 32],
                2 => setup.stay = vec![odd as u8; 16],
                _ => setup.kem_output = vec![odd as u8; setup.kem_output.len()],
            }
            let key = &net.all[i].key;
            message.setup = Some(key.sign(Purpose::CallSetup, setup.encode_to_vec()));
        }
        3 => message.boxes.iter_mut().for_each(|b| b.number = odd),
        4 => message
            .boxes
            .iter_mut()
            .for_each(|b| b.sealed = vec![odd as u8; 60]),
        5 => {
            message.confirmed = vec![pb::CallKeyConfirmed {
                ask: net.now,
                number: odd % 5,
                proof: vec![odd as u8; 16],
            }];
        }
        // Coming and going.
        6 => {
            net.sees(i, !net.all[i].in_room);
            return;
        }
        7 => {
            net.starts_again(i);
            return;
        }
        // As it was, to somebody else.
        _ => {}
    }
    if net.takes(party, to) {
        net.post(party, to, message);
    }
}

/// `n` honest ones and `bad` others, for `ms`, with everything going wrong that
/// may. In all of it honest ones hear each other but for what the network does,
/// and are right again in time after it.
fn storm(n: usize, bad: usize, seed: u64, ms: u64) -> u64 {
    let mut net = Net::seeded(n, seed);
    let evil = net.member();
    let bad: Vec<usize> = (0..bad).map(|_| net.comes(evil)).collect();
    bad.iter().for_each(|&i| net.all[i].honest = false);
    net.trouble = Trouble {
        lost: net.chance.next() % 60,
        doubled: 20,
        replayed: 20,
        late: net.chance.next() % 3_000,
    };
    net.pass_with(ms, |net| {
        for &i in &bad {
            if net.chance.of_100(20) {
                mischief(net, i);
            }
        }
        if !net.chance.of_100(4) {
            return;
        }
        let i = net.chance.below(n);
        match net.chance.below(8) {
            0 => net.connects(i, false),
            1 | 2 => net.connects(i, true),
            3 => net.sleeps(i, true),
            4 | 5 => net.sleeps(i, false),
            6 if net.all[i].starts < 2 => {
                net.all[i].starts += 1;
                net.starts_again(i);
            }
            6 => {}
            _ => {
                net.sees(i, !net.all[i].in_room);
            }
        }
    });
    for i in 0..n {
        net.sleeps(i, false);
        net.connects(i, true);
        net.sees(i, true);
    }
    // Whoever acts in bad faith goes on doing so.
    net.trouble = Trouble::default();
    let (from, who) = (net.now, net.honest());
    let who: Vec<usize> = who.into_iter().filter(|i| !bad.contains(i)).collect();
    let mut took = 0;
    net.pass_with(RIGHT_AGAIN * 2, |net| {
        for &i in &bad {
            if net.chance.of_100(20) {
                mischief(net, i);
            }
        }
        if let Some((a, b)) = net.deaf(&who) {
            took = net.now - from;
            let between = || net.between(a, b);
            assert!(
                took <= RIGHT_AGAIN,
                "{n} and {}, seed {seed}: {a} doesn't hear {b}: {}",
                bad.len(),
                between()
            );
        }
    });
    if let Some(&i) = bad.first() {
        net.shut_out(&[i]);
        net.pass(2_000);
    }
    net.is_right_again("a storm");
    took
}

/// How many storms: a night's run asks for more by `MOOSE_CALL_STORMS`.
fn storms(few: u64) -> u64 {
    let asked = std::env::var("MOOSE_CALL_STORMS").ok();
    asked.map_or(few, |n| n.parse().expect("a number"))
}

/// Runs `one` for each of so many seeds, on every processor.
fn each_seed(seeds: u64, one: impl Fn(u64) + Sync) {
    let next = AtomicU64::new(1);
    let threads = std::thread::available_parallelism().map_or(1, usize::from);
    std::thread::scope(|scope| {
        for _ in 0..threads.min(seeds as usize) {
            scope.spawn(|| {
                loop {
                    match next.fetch_add(1, Ordering::Relaxed) {
                        seed if seed <= seeds => one(seed),
                        _ => return,
                    }
                }
            });
        }
    });
}

#[test]
fn after_any_trouble_all_is_right_within_five_seconds() {
    let longest = Mutex::new(BTreeMap::new());
    each_seed(storms(12), |seed| {
        for (n, bad) in [(2, 0), (2, 1), (3, 3), (10, 1)] {
            let took = storm(n, bad, seed, 20_000);
            let mut longest = longest.lock().unwrap();
            let most: &mut u64 = longest.entry((n, bad)).or_default();
            *most = (*most).max(took);
        }
    });
    let longest = longest.into_inner().unwrap();
    println!("longest, by honest and other devices: {longest:?} ms");
}

#[test]
fn members_in_bad_faith_take_nothing_from_anybody_else() {
    // One with three devices, then three with one or more each: they send
    // anything at all, and come, go and start again all the time.
    for (members, devices, often) in [(1, 3, 2), (1, 3, 100), (3, 1, 2), (3, 3, 10)] {
        // The most keys and messages of one honest device in a minute.
        let most = Mutex::new((0, 0));
        each_seed(storms(1), |seed| {
            let mut net = Net::seeded(4, seed);
            net.agree_within(&[0, 1, 2, 3], 1_000);
            let mut bad = vec![];
            for _ in 0..members {
                let evil = net.member();
                bad.extend((0..devices).map(|_| net.comes(evil)));
            }
            bad.iter().for_each(|&i| net.all[i].honest = false);
            net.gaps.clear();
            let keys = net.all[0].sent.len();
            net.pass_with(60_000, |net| {
                for &i in &bad {
                    if net.chance.of_100(often) {
                        mischief(net, i);
                    }
                }
            });
            assert_eq!(net.gaps, BTreeMap::new(), "members {members}, seed {seed}");
            let told = |i: usize| net.all[i].keys.told.iter().flatten();
            let of_honest = |p: &&Person| (0..4).any(|k| net.device(k) == p.device);
            let said = |p: &Person| p.unheard || p.unhearing || p.shut_out;
            assert!((0..4).all(|i| !told(i).filter(of_honest).any(said)));
            let mut most = most.lock().unwrap();
            most.0 = most.0.max(net.all[0].sent.len() - keys);
            most.1 = most.1.max(net.all[0].messages);
        });
        let most = most.into_inner().unwrap();
        println!(
            "{members} with {devices} each, {often} of 100: at most {most:?} keys and messages"
        );
    }
}

#[test]
fn forty_are_right_again_too() {
    for bad in [0, 3] {
        let longest = Mutex::new(0);
        each_seed(storms(10).div_ceil(10), |seed| {
            let took = storm(40, bad, seed, 5_000);
            let mut longest = longest.lock().unwrap();
            *longest = took.max(*longest);
        });
        println!("40 and {bad}: {} ms", longest.into_inner().unwrap());
    }
}

#[test]
fn who_hears_whom_is_right_whatever_the_server_made_up() {
    // It passes on anything it ever saw, as anybody's, to anybody.
    let mut net = Net::of(4);
    net.agree_within(&[0, 1, 2, 3], 4_000);
    net.pass_with(60_000, |net| {
        let (from, _, message) = net.seen[net.chance.below(net.seen.len())].clone();
        let (a, b) = (net.chance.below(4), net.chance.below(4));
        let as_who = if net.chance.of_100(50) {
            from
        } else {
            net.all[a].party
        };
        let to = net.device(b);
        net.post(as_who, to, message);
        if net.chance.of_100(1) {
            net.starts_again(b);
        }
    });
    println!(
        "made up by the server: {} ms",
        net.is_right_again("made up")
    );
}

#[test]
fn a_call_of_forty_comes_together_on_a_thin_line() {
    for (width, most) in [(None, 1_000), (Some(1_000), 4_000), (Some(150), 20_000)] {
        let mut net = Net::of(40);
        net.width = width;
        let who = net.honest();
        let took = net.agree_within(&who, most);
        let (messages, bytes) = (net.all[7].messages, net.all[7].bytes);
        println!(
            "forty at once at {width:?} kbit/s: {took} ms, {messages} messages, {bytes} bytes"
        );
    }
}

#[test]
fn a_slow_line_misses_nothing_of_a_change() {
    for delay in [300, 600, 750, 900] {
        let mut net = Net::of(3);
        net.delay = delay;
        let ours = [0, 1, 2];
        net.agree_within(&ours, 8_000);
        net.pass(20_000);
        // Two come, the second as the change for the first is about done.
        let new = net.another();
        net.pass_with(2_100, |net| assert_eq!(net.deaf(&ours), None, "{delay}"));
        let newer = net.another();
        net.pass_with(20_000, |net| assert_eq!(net.deaf(&ours), None, "{delay}"));
        assert_eq!(net.deaf(&[0, 1, 2, new, newer]), None);
    }
}

/// Somebody has two devices in the call, and others come and go all the time.
#[test]
fn those_who_come_and_go_take_the_sound_from_nobody_with_two_devices() {
    for others in [3, 5, 8] {
        let mut net = Net::of(4);
        net.comes(net.all[0].party.identity);
        let ours = [0, 1, 2, 3, 4];
        net.agree_within(&ours, 2_000);
        net.pass(20_000);
        let others: Vec<usize> = (0..others).map(|_| net.another()).collect();
        net.pass(20_000);
        net.gaps.clear();
        let from = net.now;
        net.pass_with(300_000, |net| {
            for (k, &i) in others.iter().enumerate() {
                // Out for 11.5 seconds, in for 2.5, each at another time.
                let at = (net.now - from + k as u64 * 1_700) % 14_000;
                let is = at >= 11_500;
                if net.all[i].in_room != is {
                    net.sees(i, is);
                }
            }
        });
        let gaps = net.gaps.iter().filter(|((a, b), _)| *a < 5 && *b < 5);
        let longest = gaps.map(|(_, ms)| *ms).max().unwrap_or_default();
        println!("{} come and go: {longest} ms missed", others.len());
        assert_eq!(longest, 0);
    }
}

/// The server keeps a member's boxes back, and plays one now and then once they
/// have gone, while LiveKit's goes on listing them.
#[test]
fn boxes_kept_back_give_nobody_who_left_more_time() {
    let mut net = Net::of(3);
    net.agree_within(&[0, 1, 2], 1_000);
    net.pass(10_000);
    let (me, gone) = (net.device(0), net.device(1));
    net.kept = Some((gone, me, vec![]));
    for _ in 0..5 {
        net.another();
        net.pass(12_000);
    }
    let mut kept = net.kept.take().unwrap().2;
    kept.dedup_by_key(|b| b.number);
    assert!(kept.len() >= 5, "{}", kept.len());
    net.ghosts.insert(gone);
    (net.all[1].connected, net.all[1].asleep) = (false, true);
    net.sees(1, false);
    let from = net.now;
    let left = net.all[1].party;
    let known: Vec<_> = net.all[1].sent.iter().map(|(key, _)| *key).collect();
    for sealed in kept.into_iter().chain([Default::default()]) {
        net.pass(200_000);
        let boxes = vec![sealed];
        net.post(
            left,
            me,
            pb::CallKeyMessage {
                boxes,
                ..Default::default()
            },
        );
        net.pass(1_000);
        if net.now > from + EXPIRE_MS + 1_000 {
            let live =
                |((of, _), key): (&(PublicKey, u8), &[u8; 16])| *of == gone && known.contains(key);
            assert!(!net.all[0].ring.iter().any(live), "its keys are in use");
        }
    }
}

/// The server passes on all that a member says but the boxes, and LiveKit's plays
/// what somebody sends who has their key: they, or one who lost the right.
#[test]
fn an_answer_without_a_key_keeps_no_earlier_one_alive() {
    for third in [false, true] {
        let mut net = Net::of(3);
        net.agree_within(&[0, 1, 2], 1_000);
        net.pass(10_000);
        let (me, of) = (net.device(0), net.device(1));
        net.cut = Some((of, me));
        if third {
            net.shut_out(&[2]);
        }
        let known: Vec<_> = net.all[1].sent.iter().map(|(key, _)| *key).collect();
        let from = net.now;
        net.pass_with(10 * EXPIRE_MS, |net| {
            let live = |((whose, _), key): (&(PublicKey, u8), &[u8; 16])| {
                *whose == of && known.contains(key)
            };
            let lapsed = net.now > from + EXPIRE_MS + 1_000;
            let lives = net.all[0].ring.iter().any(live);
            assert!(!lapsed || !lives, "{} ms on", net.now - from);
            if net.now > from + EXPIRE_MS + UNHEARD_MS + 1_000 {
                let told = net.all[0].keys.told.as_ref().unwrap();
                assert!(told.iter().any(|p| p.device == of && p.unheard));
            }
        });
        net.cut = None;
        net.is_right_again("no boxes for long");
    }
}

/// A key ends also where its device has no connection to the server, or one for a
/// moment now and then: else what is recorded meanwhile could be played for long.
#[test]
fn a_key_ends_without_the_server_too() {
    for (what, cut, blinks) in [
        ("one with it for a moment now and then", vec![1], true),
        ("one without the server", vec![1], false),
        ("nobody with the server", vec![0, 1, 2], false),
    ] {
        let mut net = Net::of(3);
        net.agree_within(&[0, 1, 2], 1_000);
        net.pass(10_000);
        let from = net.now;
        cut.iter().for_each(|&i| net.connects(i, false));
        let (of, known) = (net.device(1), net.all[1].sent.len());
        let (mut heard, mut used, mut opens) = (0, 0, 0);
        net.pass_with(3_600_000, |net| {
            if blinks && (net.now - from).is_multiple_of(4_000) {
                net.connects(1, true);
            } else if blinks && (net.now - from) % 4_000 == 160 {
                net.connects(1, false);
            }
            if blinks && (net.now - from).is_multiple_of(60_000) {
                // Whoever comes in anew is given what is in use then.
                net.starts_again(0);
            }
            if net.hears(0, 1) {
                heard = net.now - from;
            }
            used = used.max(net.now - net.all[1].sent.last().unwrap().1);
            let held = net.all[0].ring.iter().filter(|((d, _), _)| *d == of);
            for (key, since) in &net.all[1].sent {
                if held.clone().any(|(_, k)| k == key) {
                    opens = opens.max(net.now - since);
                }
            }
        });
        let keys = net.all[1].sent.len() - known;
        println!(
            "{what}: heard until {heard} ms, {keys} keys, one in use for {used} ms, what is up to {opens} ms old opens"
        );
        assert!(blinks || heard <= EXPIRE_MS);
        assert!(used <= 2 * EXPIRE_MS - 60_000 + 1_000);
        assert!(opens <= 3 * EXPIRE_MS - 60_000 + 1_000);
        cut.iter().for_each(|&i| net.connects(i, true));
        net.is_right_again(what);
    }
}

#[test]
fn a_pair_key_goes_once_it_was_not_renewed() {
    // Whoever left: what opens the boxes they were given goes.
    let mut net = Net::of(3);
    net.agree_within(&[0, 1, 2], 1_000);
    let left = net.device(2);
    net.sees(2, false);
    net.pass(EXPIRE_MS + 1_000);
    assert!(!net.all[0].keys.listeners.contains_key(&left));
    assert!(net.all[0].keys.listeners.contains_key(&net.device(1)));
    // Who is away from the server for so long knows neither that they hear it.
    net.connects(0, false);
    net.pass(EXPIRE_MS + UNHEARD_MS + 1_000);
    let told = net.all[0].keys.told.as_ref().unwrap();
    assert!(told.iter().all(|p| p.unhearing && p.unheard), "{told:?}");
    net.connects(0, true);
    net.is_right_again("away for long");
}

#[test]
fn whoever_comes_after_many_were_taken_off_waits_for_none_of_them() {
    let mut net = Net::of(4);
    let off: Vec<usize> = (0..20).map(|_| net.another()).collect();
    net.agree_within(&net.honest(), 5_000);
    net.pass(20_000);
    for i in off {
        net.shut_out(&[i]);
        net.pass(1_000);
    }
    let new = net.another();
    let took = net.agree_within(&[0, 1, 2, 3, new], 3_000);
    println!("one comes after 20 were taken off: {took} ms");
}

/// Its ask had the number of a clock that was wrong, and nobody answered it.
#[test]
fn an_ask_of_a_clock_that_was_wrong_silences_nobody_for_good() {
    let mut net = Net::of(2);
    net.agree_within(&[0, 1], 1_000);
    let new = net.another();
    net.all[new].ahead = 3_600_000;
    net.starts_again(new);
    net.sees(new, false);
    net.pass(ASK_KEPT_MS + 1_000);
    net.all[new].ahead = 0;
    net.starts_again(new);
    println!(
        "a clock that was wrong: {} ms",
        net.is_right_again("wrong clock")
    );

    // Or it was answered, and they come back once the clock is right.
    let mut net = Net::of(2);
    let new = net.another();
    net.all[new].ahead = 3_600_000;
    net.starts_again(new);
    net.pass(10_000);
    net.sees(new, false);
    net.pass(EXPIRE_MS + 10_000);
    net.all[new].ahead = 0;
    net.starts_again(new);
    net.sees(new, true);
    println!("and back: {} ms", net.is_right_again("wrong clock before"));
}

/// Somebody who may be there names an entry of the log that nobody has, over and
/// over, so that each app looks for it at the server.
#[test]
fn whom_the_sound_does_not_go_to_is_said_whatever_others_ask() {
    let mut net = Net::of(3);
    let bad = net.another();
    net.all[bad].honest = false;
    net.agree_within(&[0, 1, 2], 1_000);
    net.shut_out(&[2]);
    let (to, party) = (net.all[0].party, net.all[bad].party);
    let mut said = 0;
    let from = net.now;
    net.pass_with(60_000, |net| {
        if net.now % 100 == 0 {
            let one = &net.all[bad];
            let head = (999, hash(999));
            let mine = (party, one.keys.stay);
            let asked = call_keys::ask(
                &one.key,
                one.keys.place,
                mine,
                to,
                net.now + 9_000_000,
                head,
            );
            let ask = Some(asked.signed);
            let message = pb::CallKeyMessage {
                ask,
                ..Default::default()
            };
            net.post(party, to.device, message);
        }
        let told = net.all[0].keys.told.iter().flatten();
        let out = told.filter(|p| p.shut_out).count() as u64;
        said += if net.now > from + 10_000 {
            out * TICK
        } else {
            0
        };
    });
    println!("said for {said} of 50000 ms");
    assert!(said >= 40_000);
}

/// Ten devices of one member start again all the time, or say nothing.
#[test]
fn one_member_with_many_devices_costs_little() {
    for silent in [false, true] {
        let mut net = Net::of(3);
        net.agree_within(&[0, 1, 2], 1_000);
        net.pass(5_000);
        let bad = net.member();
        let theirs: Vec<usize> = (0..10).map(|_| net.comes(bad)).collect();
        theirs.iter().for_each(|&i| net.all[i].honest = false);
        if silent {
            theirs.iter().for_each(|&i| net.connects(i, false));
        }
        net.pass(30_000);
        net.gaps.clear();
        let bytes = net.all[0].bytes;
        net.pass_with(60_000, |net| {
            let i = theirs[net.chance.below(10)];
            if !silent && net.chance.of_100(20) {
                net.starts_again(i);
            }
        });
        let rate = (net.all[0].bytes - bytes) * 8 / 60_000;
        println!("ten devices of one member, silent {silent}: {rate} kbit/s of each");
        assert!(rate <= 40);
        assert_eq!(net.gaps, BTreeMap::new());
        assert!(
            !net.all[0].keys.asks_many(),
            "it takes them for a full call"
        );
    }
}

#[test]
fn a_very_large_call_is_told_in_turns() {
    let mut net = Net::of(1);
    let others: BTreeMap<_, _> = (0..501).map(|_| (net.member(), net.member())).collect();
    net.ghosts = others.keys().copied().collect();
    net.allowed.extend(others);
    net.allowed_before = net.allowed.clone();
    net.look();
    let first = |net: &Net| match &net.letters[..] {
        [(_, Letter::Asked(0, to))] => to.len(),
        _ => 0,
    };
    assert_eq!(first(&net), call_keys::REQUEST_MOST);
    net.letters.clear();
    let now = net.now;
    net.all[0].keys.passed_on(&[], 1, now);
    net.step(0);
    assert_eq!(first(&net), 1);
}

#[test]
fn a_clock_set_back_costs_nothing() {
    let mut net = Net::of(1);
    net.another();
    net.all[0].ahead = 3_600_000;
    net.pass(5_000);
    // Its app starts again with its clock set right: its asks have lower numbers
    // than those before.
    net.all[0].ahead = 0;
    net.starts_again(0);
    println!("clock set back: {} ms", net.is_right_again("clock"));
}

#[test]
fn a_device_with_an_older_log_gets_keys_once_it_is_told() {
    let mut net = Net::of(3);
    net.agree_within(&[0, 1, 2], 1_000);
    net.pass(5_000);
    let out = net.another();
    net.pass(5_000);
    net.shut_out(&[out]);
    // One missed the entry; the next ask to it names it.
    net.all[0].log = net.newest - 1;
    net.starts_again(1);
    net.pass(2_000);
    assert_eq!(net.all[0].log, net.newest, "it fetched what it lacked");
    net.is_right_again("an older log");
}
