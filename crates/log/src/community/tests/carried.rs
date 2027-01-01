//! What counts of the side of a split that lost ([`super::super::carried`]),
//! step by step and with random sides.

use sha2::{Digest, Sha256};

use super::*;

/// The same numbers for the same seed.
struct Draws(u64);

impl Draws {
    fn any(&mut self, below: usize) -> usize {
        self.0 = self.0.wrapping_mul(0x5851_f42d_4c95_7f2d).wrapping_add(1);
        let mixed = (self.0 ^ (self.0 >> 31)).wrapping_mul(0x9e37_79b9_7f4a_7c15);
        (mixed >> 33) as usize % below
    }
}

fn person(n: u8) -> Person {
    Person {
        key: SigningKey::from_seed(&[n; 32]),
        recovery: RecoveryKey::from_seed([n + 100; 32]),
    }
}

fn unban(who: &Person) -> PbChange {
    PbChange::Unban(pb::Unban {
        member: who.id().to_vec(),
    })
}

fn timeout(who: &Person, until: u64) -> PbChange {
    PbChange::Timeout(pb::Timeout {
        member: who.id().to_vec(),
        until,
        ..Default::default()
    })
}

fn permits(role: Id, permissions: Permissions) -> PbChange {
    PbChange::EditRole(pb::EditRole {
        role,
        permissions: Some(permissions.0),
        ..Default::default()
    })
}

fn carries(entries: &[Signed]) -> PbChange {
    PbChange::LostBranch(pb::LostBranch {
        entries: entries.to_vec(),
    })
}

const FAR: u64 = 1 << 40;

/// A community of an owner (0), two moderators (1, 2) and four more, of whom
/// all but the last have the regulars' role; with a channel, and a copy.
#[derive(Clone)]
struct Scene {
    people: Vec<Person>,
    regular: Id,
    channel: Id,
    at_split: Log,
    /// Whether entries are checked as a server checks new ones.
    checked: bool,
}

fn scene() -> Scene {
    let people: Vec<Person> = (1..=7).map(person).collect();
    let owner = &people[0];
    let mut log = Log::found(owner);
    for who in &people[1..] {
        let code = who.id().to_vec();
        log.by(owner, invite_for(&code, who));
        log.by(who, join(who, &code));
    }
    let all = Permissions::MANAGE_ROLES
        .union(Permissions::KICK_MEMBERS)
        .union(Permissions::BAN_MEMBERS)
        .union(Permissions::TIMEOUT_MEMBERS)
        .union(Permissions::CREATE_INVITE)
        .union(Permissions::SEND_MESSAGES)
        .union(Permissions::ATTACH_FILES);
    let regular = log.by(owner, role("Regular", Permissions::NONE)).sequence;
    log.by(owner, permits(regular, Permissions::ATTACH_FILES));
    let staff = log.by(owner, role("Staff", all)).sequence;
    let up = PbChange::MoveRole(pb::MoveRole {
        role: staff,
        position: 2,
    });
    log.by(owner, up);
    log.by(owner, set_roles(&people[1], &[staff]));
    log.by(owner, set_roles(&people[2], &[staff]));
    for who in &people[3..6] {
        log.by(owner, set_roles(who, &[regular]));
    }
    let channel = log.by(owner, self::channel("general", 0)).sequence;
    log.by(owner, community_copies(&["b.example"], &[]));
    Scene {
        people,
        regular,
        channel,
        at_split: log,
        checked: true,
    }
}

impl Scene {
    /// The role that `people[1]` holds.
    fn staff(&self) -> Id {
        let mo = &self.at_split.state.members[&self.people[1].id()];
        *mo.roles.first().unwrap()
    }

    fn taken_over(&self) -> Log {
        let mut new = self.at_split.clone();
        let owner = &self.people[0];
        let reports = vec![report(&new, owner, FAILOVER_AFTER_SECONDS)];
        let head = new.state.head_sequence;
        new.by(owner, failover("b.example", 7, head, reports));
        new
    }

    fn side(&self, changes: Vec<(usize, PbChange)>) -> Vec<Signed> {
        let mut old = self.at_split.clone();
        for (by, change) in changes {
            old.by(&self.people[by], change);
        }
        after_fork(&old, &self.at_split)
    }

    fn overwrites(&self, deny: Permissions) -> PbChange {
        let target = pb::set_overwrite::Target::Channel(self.channel);
        let subject = Subject::Role(self.regular);
        overwrite(target, subject, Permissions::NONE, deny)
    }

    fn tries(&self, log: &mut Log, by: &Person, change: PbChange) -> bool {
        let new = log.clone().next(&by.key, change.clone());
        if self.checked && log.state.check_new(&new).is_err() {
            return false;
        }
        log.try_by(by, change).is_ok()
    }

    /// Someone changes something, or tries to.
    fn step(&self, log: &mut Log, draws: &mut Draws, by: usize) {
        let author = &self.people[by];
        let who = &self.people[1 + draws.any(6)];
        let code = [
            log.state.head_sequence as u8,
            by as u8,
            draws.any(256) as u8,
        ];
        let change = match draws.any(12) {
            0 | 1 => kick(who),
            2 => ban(who),
            3 => timeout(who, log.time + 1_000 + draws.any(5) as u64 * 1_000),
            4 => timeout(who, 0),
            5 => set_roles(who, &[]),
            6 => set_roles(who, &[self.regular]),
            7 => permits(self.regular, Permissions::NONE),
            8 => permits(self.regular, Permissions::ATTACH_FILES),
            9 => self.overwrites(Permissions::SEND_MESSAGES),
            10 => self.overwrites(Permissions::NONE),
            _ => {
                // Somebody who is out, if any.
                let gone = |p: &&Person| self.checked && !log.state.is_member(&p.id());
                let who = self.people[1..].iter().find(gone).unwrap_or(who);
                self.tries(log, author, unban(who));
                if self.tries(log, author, invite_for(&code, who)) {
                    self.tries(log, who, join(who, &code));
                }
                return;
            }
        };
        self.tries(log, author, change);
    }
}

/// Who may do what: all that a side carried over may touch.
fn access(c: &Community) -> String {
    let members = c.members.iter().map(|(key, m)| {
        let version = m.identity.document().version;
        (key, &m.roles, m.timeout_until, version)
    });
    let members: Vec<_> = members.collect();
    let roles: Vec<_> = c.roles.iter().map(|(id, r)| (id, r.permissions)).collect();
    let channels = c
        .channels
        .iter()
        .map(|(id, c)| (id, &c.overwrites, c.synced));
    let channels: Vec<_> = channels.collect();
    let bans: Vec<_> = c.bans.keys().collect();
    format!("{members:?} {bans:?} {roles:?} {channels:?}")
}

/// Banned and unbanned, timed out and lifted, taken away and given back: the
/// end counts, carried whole or entry by entry.
#[test]
fn what_was_given_back_on_the_lost_side_is_given_back_here() {
    let s = scene();
    let [_, _, _, carol, dave, ..] = &s.people[..] else {
        unreachable!()
    };
    let again = |who: &Person, by: usize, at: usize| {
        let code = who.id().to_vec();
        let code = [&code[..], b"again"].concat();
        vec![(by, invite_for(&code, who)), (at, join(who, &code))]
    };
    let mut kicked = vec![(1, kick(carol))];
    kicked.extend(again(carol, 1, 3));
    kicked.push((1, set_roles(carol, &[s.regular])));
    let mut banned = vec![(1, ban(dave)), (1, unban(dave))];
    banned.extend(again(dave, 1, 4));
    banned.push((1, set_roles(dave, &[s.regular])));
    let sides = [
        kicked,
        banned,
        vec![(1, timeout(carol, FAR)), (2, timeout(carol, 0))],
        vec![
            (1, set_roles(carol, &[])),
            (2, set_roles(carol, &[s.regular])),
        ],
        vec![
            (0, permits(s.regular, Permissions::NONE)),
            (0, permits(s.regular, Permissions::ATTACH_FILES)),
        ],
        vec![
            (0, s.overwrites(Permissions::SEND_MESSAGES)),
            (0, s.overwrites(Permissions::NONE)),
        ],
    ];
    for (nth, side) in sides.into_iter().enumerate() {
        let most = side.len();
        let lost = s.side(side);
        let new = s.taken_over();
        let before = access(&new.state);
        for part in [most, 1] {
            let mut new = new.clone();
            for entries in lost.chunks(part) {
                assert!(new.state.passed_over(entries, new.time).is_empty());
                new.by(&s.people[5], carries(entries));
            }
            assert_eq!(access(&new.state), before, "{nth} by {part}");
            assert!(new.state.left_to_carry(&lost).is_empty());
        }
        let mut half = new.clone();
        half.by(&s.people[5], carries(&lost[..1]));
        assert_ne!(access(&half.state), before, "{nth}");
        let held = half.state.narrowed_by_lost(&lost).unwrap().unwrap();
        assert_eq!(access(&held), before, "{nth}");
    }
}

/// Carried first or in between, it takes nothing from what the real one says.
#[test]
fn a_side_made_up_holds_up_nothing_of_the_real_one() {
    let s = scene();
    let (carol, eve) = (&s.people[3], &s.people[6]);
    let real = s.side(vec![(1, kick(eve)), (1, timeout(carol, FAR))]);
    let code = b"eve's other".to_vec();
    let made_up = s.side(vec![
        (1, invite_for(&code, eve)),
        (6, PbChange::Leave(pb::Leave {})),
        (6, join(eve, &code)),
    ]);
    for made_up_at in 0..3 {
        let mut new = s.taken_over();
        for at in 0..3 {
            if at == made_up_at {
                new.by(eve_or(&new, eve, carol), carries(&made_up));
            }
            if let Some(entry) = real.get(at) {
                assert_eq!(new.state.left_to_carry(&real), &real[at..]);
                new.by(carol, carries(std::slice::from_ref(entry)));
            }
        }
        assert!(!new.state.is_member(&eve.id()), "{made_up_at}");
        assert_eq!(new.state.members[&carol.id()].timeout_until, FAR);
        assert!(new.state.left_to_carry(&real).is_empty());
        // Nor does the same count again after somebody here let them in.
        new.by(&s.people[0], invite_for(b"back", eve));
        new.by(eve, join(eve, b"back"));
        assert!(new.try_by(carol, carries(&real)).is_err());
        let more = [&real[..], &s_more(&s, &real, carol)[..]].concat();
        new.by(carol, carries(&more));
        assert!(new.state.is_member(&eve.id()));
    }
}

fn eve_or<'a>(log: &Log, eve: &'a Person, other: &'a Person) -> &'a Person {
    if log.state.is_member(&eve.id()) {
        eve
    } else {
        other
    }
}

/// `side` with one entry more, by `by`.
fn s_more(s: &Scene, side: &[Signed], by: &Person) -> Vec<Signed> {
    let mut old = s.at_split.clone();
    for signed in side {
        old.state.apply(signed).unwrap();
        old.entries.push(signed.clone());
    }
    let from = old.entries.len();
    old.time += 1_000;
    old.by(by, PbChange::Leave(pb::Leave {}));
    old.entries[from..].to_vec()
}

/// One dismissed here takes nobody's place away by what they do at the old
/// server; and nobody let in again here goes by what was done there.
#[test]
fn a_removal_counts_only_by_who_may_and_against_nobody_let_in_again() {
    let s = scene();
    let (owner, dave) = (&s.people[0], &s.people[4]);
    let lost = s.side(vec![(1, kick(dave))]);
    for since in [set_roles(&s.people[1], &[]), kick(&s.people[1])] {
        let mut new = s.taken_over();
        new.by(owner, since);
        assert_eq!(new.state.passed_over(&lost, new.time), lost);
        assert_eq!(
            access(&new.state.narrowed_by_lost(&lost).unwrap().unwrap()),
            access(&new.state)
        );
        new.by(owner, carries(&lost));
        assert!(new.state.is_member(&dave.id()));
    }
    let mut new = s.taken_over();
    new.by(owner, kick(dave));
    new.by(owner, invite_for(b"back", dave));
    new.by(dave, join(dave, b"back"));
    assert_eq!(new.state.passed_over(&lost, new.time), lost);
    new.by(owner, carries(&lost));
    assert!(new.state.is_member(&dave.id()));
    // Who only went and came back by themselves is out.
    let mut new = s.taken_over();
    new.by(owner, invite_for(b"back", dave));
    new.by(dave, PbChange::Leave(pb::Leave {}));
    new.by(dave, join(dave, b"back"));
    new.by(owner, carries(&lost));
    assert!(!new.state.is_member(&dave.id()));
}

/// Who are who on one side: they may have changed keys there.
#[derive(Clone)]
struct Way {
    scene: Scene,
    log: Log,
}

impl Way {
    fn changes_keys(&mut self, who: usize, seed: u8) -> bool {
        let old = &self.scene.people[who];
        if !self.log.state.is_member(&old.id()) {
            return false;
        }
        let key = SigningKey::from_seed(&[seed; 32]);
        let statement = sign_rotation(&old.recovery, old.id(), key.public(), self.log.time);
        let change = rotate(statement, old.document_by(&key, 1));
        self.log.try_key(&key, change).unwrap();
        self.scene.people[who].key = key;
        true
    }

    fn step(&mut self, draws: &mut Draws, keys: &mut Vec<(usize, PublicKey)>) {
        if draws.any(6) == 0 {
            let who = 1 + draws.any(5);
            if self.changes_keys(who, 200 - keys.len() as u8) {
                keys.push((who, self.scene.people[who].id()));
            }
            return;
        }
        let by = draws.any(3);
        self.scene.step(&mut self.log, draws, by);
    }
}

/// The community goes on at another server, the one before being out of reach.
fn taken_over_by(log: &mut Log, owner: &Person, from: &str, to: &str, space: u64) {
    let at = log.time + 10;
    let hub = Host::parse(from).unwrap();
    let since = at - FAILOVER_AFTER_SECONDS;
    let reports = vec![sign_reachability(&owner.key, &log.state, &hub, since, at)];
    let head = log.state.head_sequence;
    log.by(owner, failover(to, space, head, reports));
}

/// Those of the random tests: `few`, or as `MOOSE_FAILOVERS` says.
fn seeds(few: std::ops::Range<u64>) -> std::ops::Range<u64> {
    std::env::var("MOOSE_FAILOVERS").map_or(few, |range| {
        let seed = |s: &str| s.parse::<u64>().unwrap();
        match range.split_once("..") {
            Some((from, to)) => seed(from)..seed(to),
            None => seed(&range)..seed(&range) + 1,
        }
    })
}

/// Whatever moderators took from somebody before the split before and the owner
/// gave back there stays given back, or it is listed: at random, with the side
/// that knows of it in parts between parts of others that know of some only,
/// before and after the moderators may act here again.
#[test]
fn whatever_was_given_back_before_the_split_before_stays_or_is_listed() {
    let (mut late, mut listed) = (0, 0);
    let few = 0..150;
    let seeds = seeds(few.clone());
    let enough = seeds == few;
    for seed in seeds {
        let mut draws = Draws(seed);
        let mut s = scene();
        let owner = &person(1);
        s.at_split.by(owner, permits(s.staff(), Permissions::ALL));
        s.at_split.by(owner, proven_invite(b"open"));
        s.at_split.by(owner, community_copies(&["c.example"], &[]));
        let more = s
            .at_split
            .by(owner, role("More", Permissions::NONE))
            .sequence;
        let had = s.at_split.state.roles[&s.regular].permissions;
        let victims = [4, 5].map(|i| s.people[i].clone());
        let (send, none) = (Permissions::SEND_MESSAGES, Permissions::NONE);
        let mut old = s.at_split.clone();
        for _ in 0..1 + draws.any(2) {
            for _ in 0..1 + draws.any(6) {
                let by = &s.people[1 + draws.any(2)];
                let who = &victims[draws.any(2)];
                let takes = match draws.any(7) {
                    0 => kick(who),
                    1 => ban(who),
                    2 => timeout(who, FAR + draws.any(3) as u64),
                    3 => set_roles(who, &[]),
                    4 => permits(s.regular, none),
                    5 => permits(s.regular, had.minus(Permissions::ATTACH_FILES)),
                    _ => s.overwrites(if draws.any(2) == 0 { send } else { VIEW }),
                };
                s.tries(&mut old, by, takes);
                if draws.any(3) == 0 {
                    let roles = [s.regular, more];
                    let carol = &s.people[3];
                    s.tries(
                        &mut old,
                        owner,
                        set_roles(carol, &roles[..1 + draws.any(2)]),
                    );
                }
            }
            for who in &victims {
                s.tries(&mut old, owner, unban(who));
                let back = |old: &mut Log| {
                    let joins = proven_join(old, who, b"open");
                    old.state.is_member(&who.id()) || s.tries(old, who, joins)
                };
                if !back(&mut old) {
                    // A ban lifted ends a time-out they left with.
                    old.by(owner, ban(who));
                    old.by(owner, unban(who));
                    assert!(back(&mut old));
                }
                s.tries(&mut old, owner, timeout(who, 0));
                s.tries(&mut old, owner, set_roles(who, &[s.regular]));
            }
            s.tries(&mut old, owner, permits(s.regular, had));
            s.tries(&mut old, owner, s.overwrites(none));
        }
        let first = after_fork(&old, &s.at_split);
        taken_over_by(&mut s.at_split, owner, "a.example", "b.example", 7);
        let until = s.at_split.time + 50_000;
        let mut real = vec![];
        for who in [1, 2] {
            if draws.any(4) > 0 {
                real.push((0, timeout(&s.people[who], until)));
            }
        }
        let mut rest = &first[..];
        while !rest.is_empty() {
            let (part, left) = rest.split_at(1 + draws.any(rest.len().min(25)));
            real.push((0, carries(part)));
            rest = left;
        }
        let real = s.side(real);
        taken_over_by(&mut s.at_split, owner, "b.example", "c.example", 8);
        let split = s.at_split.state.failover_base.clone().unwrap();
        let mut new = s.at_split.clone();
        let mut lies = 2 + draws.any(3);
        while lies > 0 || !new.state.left_to_carry(&real).is_empty() {
            match draws.any(4) {
                0 => new.time = new.time.max(until + 1_000),
                1 | 2 if lies > 0 => {
                    lies -= 1;
                    let real_done = new.state.left_to_carry(&real).is_empty();
                    late += usize::from(real_done && new.time > until);
                    let mut there = s.at_split.clone();
                    (there.state, there.time) = ((*split).clone(), split.head_time + 1);
                    let from = there.entries.len();
                    let mut rest = &first[..(1 + draws.any(first.len())).min(25)];
                    while !rest.is_empty() {
                        let (part, left) = rest.split_at(1 + draws.any(rest.len()));
                        there.by(&s.people[6], carries(part));
                        rest = left;
                    }
                    let side = there.entries[from..].to_vec();
                    let _ = new.try_by(&s.people[6], carries(&side));
                }
                _ => {
                    let rest = new.state.left_to_carry(&real);
                    if !rest.is_empty() {
                        let part = rest[..1 + draws.any(rest.len())].to_vec();
                        for one in &part {
                            new.by(owner, carries(std::slice::from_ref(one)));
                        }
                    }
                }
            }
        }
        let list = listed_before(&new);
        for who in victims.iter().map(Person::id) {
            let now = new.state.members.get(&who);
            let banned = new.state.bans.contains_key(&who);
            let as_was = now.is_some_and(|m| m.roles.contains(&s.regular)) && !banned;
            assert!(as_was || list.contains(&who), "{seed}: {who:?}");
            listed += usize::from(!as_was);
        }
        // The press does it, and nothing is left of the list but whom an invite
        // brings back.
        for (_, given) in new.state.given_before(&new.entries) {
            let change = match given {
                Given::Unban(who) => PbChange::Unban(pb::Unban {
                    member: who.to_vec(),
                }),
                Given::Roles(who, more) => {
                    let all = new.state.members[&who].roles.union(&more);
                    PbChange::SetMemberRoles(pb::SetMemberRoles {
                        member: who.to_vec(),
                        roles: all.copied().collect(),
                    })
                }
                Given::Join(_) => continue,
            };
            // Another entry may have given the same.
            let _ = new.try_by(owner, change);
        }
        let left = new.state.given_before(&new.entries);
        let only_join = left
            .iter()
            .all(|(_, given)| matches!(given, Given::Join(_)));
        assert!(only_join, "{seed}: {left:?}");
    }
    assert!(!enough || late > 0 && listed > 10, "{late} {listed}");
}

/// Whom the list names that apps show of what was given back before the split
/// before.
fn listed_before(log: &Log) -> BTreeSet<PublicKey> {
    let all = log.state.given_before(&log.entries).into_iter();
    all.map(|(_, given)| match given {
        Given::Unban(who) | Given::Join(who) | Given::Roles(who, _) => who,
    })
    .collect()
}

/// Something somebody may have taken from them and be given back.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
enum Right {
    /// Being a member.
    Here(usize),
    /// Not being banned.
    Free(usize),
    Role(usize, Id),
    /// Of a role, one permission.
    May(Id, u64),
    /// The same in the channel.
    There(Id, u64),
}

/// An entry of a side, with the states around it.
#[derive(Clone)]
struct Did {
    at: usize,
    before: Community,
    after: Community,
    author: PublicKey,
    change: PbChange,
}

/// Decides apart from the code under test who took and gave what: by asking,
/// for each right by itself, whether the log would take that from the one who
/// did it.
#[derive(Clone)]
struct Judge {
    people: Vec<PublicKey>,
    all: Vec<Right>,
    channel: Id,
    /// What was taken by whoever may, and by which entries, that nobody gave
    /// back, both as far as can be said for certain.
    gone: BTreeMap<Right, BTreeSet<usize>>,
    /// The same where either is only possible.
    perhaps: BTreeMap<Right, BTreeSet<usize>>,
    /// Those of the side before that may have counted.
    seen: BTreeSet<usize>,
    /// Taken here by an entry of this log.
    here: BTreeSet<Right>,
}

impl Judge {
    fn new(s: &Scene, roles: &[Id]) -> Self {
        let bits = |p: Permissions| (0..64).map(|n| 1 << n).filter(move |bit| p.0 & bit != 0);
        let some = Permissions::ATTACH_FILES.union(Permissions::MANAGE_MESSAGES);
        let mut all: Vec<Right> = (1..6)
            .flat_map(|i| [Right::Here(i), Right::Free(i)])
            .collect();
        for role in roles {
            all.extend((1..6).map(|i| Right::Role(i, *role)));
            all.extend(bits(some).map(|bit| Right::May(*role, bit)));
            all.extend(bits(some).map(|bit| Right::There(*role, bit)));
        }
        Self {
            people: s.people.iter().map(Person::id).collect(),
            all,
            channel: s.channel,
            gone: BTreeMap::new(),
            perhaps: BTreeMap::new(),
            seen: BTreeSet::new(),
            here: BTreeSet::new(),
        }
    }

    fn has(&self, c: &Community, right: Right) -> bool {
        match right {
            Right::Here(i) => c.is_member(&self.people[i]),
            Right::Free(i) => !c.bans.contains_key(&self.people[i]),
            Right::Role(i, role) => {
                let member = c.members.get(&self.people[i]);
                member.is_some_and(|m| m.roles.contains(&role))
            }
            Right::May(role, bit) => c.roles[&role].permissions.0 & bit != 0,
            Right::There(role, bit) => {
                let all = &c.channels[&self.channel].overwrites;
                all.get(&Subject::Role(role))
                    .is_some_and(|o| o.allow.0 & bit != 0)
            }
        }
    }

    /// Whether `of` may take `right`, or give it, where the log is at `here`,
    /// whatever else its entry does.
    fn may(&self, here: &Community, of: &Did, right: Right, gives: bool, time: u64) -> bool {
        let mut c = here.clone();
        if let Right::Here(i) | Right::Free(i) | Right::Role(i, _) = right {
            let key = self.people[i];
            if !gives || matches!(right, Right::Role(..)) {
                c.bans.remove(&key);
            }
            if !c.members.contains_key(&key)
                && let Some(member) = of.before.members.get(&key).or(of.after.members.get(&key))
            {
                let mut member = member.clone();
                member.roles.clear();
                c.members.insert(key, member);
            }
        }
        let change = match right {
            // By the invite of the owner's that is good for ever.
            Right::Here(_) if gives => return true,
            Right::Free(i) if gives => {
                c.bans.insert(self.people[i], String::new());
                of.change.clone()
            }
            Right::Role(i, role) if matches!(of.change, PbChange::SetMemberRoles(_)) => {
                let roles = &mut c.members.get_mut(&self.people[i]).unwrap().roles;
                let mut then = roles.clone();
                if gives {
                    roles.remove(&role);
                    then.insert(role);
                } else {
                    roles.insert(role);
                    then.remove(&role);
                }
                PbChange::SetMemberRoles(pb::SetMemberRoles {
                    member: self.people[i].to_vec(),
                    roles: then.into_iter().collect(),
                })
            }
            Right::May(role, bit) => {
                let all = &mut c.roles.get_mut(&role).unwrap().permissions;
                let (without, with) = (Permissions(all.0 & !bit), Permissions(all.0 | bit));
                *all = if gives { without } else { with };
                permits(role, if gives { with } else { without })
            }
            Right::There(role, bit) => {
                let all = &mut c.channels.get_mut(&self.channel).unwrap().overwrites;
                let o = all.entry(Subject::Role(role)).or_default();
                let (without, with) = (Permissions(o.allow.0 & !bit), Permissions(o.allow.0 | bit));
                o.allow = if gives { without } else { with };
                let target = pb::set_overwrite::Target::Channel(self.channel);
                let then = if gives { with } else { without };
                overwrite(target, Subject::Role(role), then, Permissions::NONE)
            }
            _ => of.change.clone(),
        };
        // Or the whole of it, as the log takes it.
        let whole = !matches!(of.change, PbChange::Join(_));
        c.takes_from(&of.author, &change, time)
            || whole && here.takes_from(&of.author, &of.change, time)
    }

    /// What `of` took and gave, and whether whoever made it may do all of it
    /// where the log is at `here`: each right, whether it gave that, whether it
    /// may have, and whether it did for certain.
    fn weighs(&self, here: &Community, of: &Did, time: u64) -> Vec<(Right, bool, bool, bool)> {
        let all = self.all.iter().filter_map(|right| {
            let (was, now) = (self.has(&of.before, *right), self.has(&of.after, *right));
            (was != now).then(|| (*right, now, self.may(here, of, *right, now, time)))
        });
        let mut all: Vec<_> = all.collect();
        // Whoever is put out loses all they have here, and one banned is out.
        for (lost, gives, may) in all.clone() {
            let (Right::Here(out) | Right::Free(out)) = lost else {
                continue;
            };
            let too = |right: &&Right| match right {
                Right::Here(i) => *i == out,
                Right::Role(i, _) => *i == out && self.has(here, **right),
                _ => false,
            };
            let known: Vec<Right> = all.iter().map(|(right, ..)| *right).collect();
            let too = self.all.iter().filter(too);
            let too = too.filter(|right| !gives && !known.contains(right));
            all.extend(too.map(|right| (*right, false, may)));
        }
        let certain = all.iter().all(|(.., may)| *may)
            && match &of.change {
                PbChange::Join(_) => !here.bans.contains_key(&of.author),
                change => here.takes_from(&of.author, change, time),
            };
        all.into_iter()
            .map(|(right, gives, may)| (right, gives, may, certain))
            .collect()
    }

    /// `came`: it counted where it was carried before.
    fn counts(&mut self, at: usize, weighed: Vec<(Right, bool, bool, bool)>, came: bool) {
        let first = !self.seen.contains(&at);
        if came {
            self.seen.insert(at);
        }
        for (right, gives, may, certain) in weighed {
            let certain = certain && first;
            let (gone, perhaps) = (&mut self.gone, &mut self.perhaps);
            let (gone, perhaps) = (gone.entry(right), perhaps.entry(right));
            let (gone, perhaps) = (gone.or_default(), perhaps.or_default());
            if gives {
                gone.retain(|by| *by > at || !may);
                perhaps.retain(|by| *by > at || !certain);
            } else {
                gone.extend(certain.then_some(at));
                perhaps.extend(may.then_some(at));
            }
        }
    }

    /// `of` in a few words.
    fn tells(&self, of: &Did) -> String {
        let who = |key: &[u8]| {
            let known = |of: &PublicKey| of.to_vec() == key;
            self.people.iter().position(known).unwrap_or(99)
        };
        let what = match &of.change {
            PbChange::Kick(c) => format!("kicks {}", who(&c.member)),
            PbChange::Ban(c) => format!("bans {}", who(&c.member)),
            PbChange::Unban(c) => format!("unbans {}", who(&c.member)),
            PbChange::SetMemberRoles(c) => format!("{} has {:?}", who(&c.member), c.roles),
            PbChange::Timeout(c) => format!("times {} out to {}", who(&c.member), c.until),
            PbChange::EditRole(c) => format!("{} may {:?}", c.role, c.permissions),
            PbChange::SetOverwrite(c) => format!("{:?} may there {}", c.subject, c.allow),
            PbChange::Join(_) => "joins".into(),
            _ => "does something else".into(),
        };
        format!("{}: {} {what}", of.at, who(&of.author.to_vec()))
    }

    /// This log itself takes and gives: that stands.
    fn decides(&mut self, was: &Community, now: &Community) {
        for right in self.all.clone() {
            let (was, now) = (self.has(was, right), self.has(now, right));
            if was && !now {
                self.here.insert(right);
            } else if now && !was {
                self.here.remove(&right);
                self.gone.remove(&right);
            }
        }
    }
}

/// Each of `entries`, which go on from `base`, numbered from `from`.
fn each_did(base: &Community, entries: &[Signed], from: usize) -> BTreeMap<Hash, Did> {
    let mut state = base.clone();
    let all = entries.iter().enumerate().map(|(n, signed)| {
        let before = state.clone();
        state.apply(signed).unwrap();
        let (entry, author) = open_entry(signed).unwrap();
        let did = Did {
            at: from + n,
            before,
            after: state.clone(),
            author,
            change: entry.change.unwrap(),
        };
        (entry_hash(signed), did)
    });
    all.collect()
}

/// Whoever has something at the end has it from somebody who may give it, and
/// whoever is without it lost it to somebody who may take it, or stands in the
/// list: at random, on one side or two, by moderators and an admin who lose
/// here what they could do there.
#[test]
fn whoever_gave_and_took_might() {
    let (mut taken, mut given, mut refused, mut listed) = (0, 0, 0, 0);
    let few = 0..600;
    let seeds = seeds(few.clone());
    let enough = seeds == few;
    // In the first somebody is only listed; the others once gave a role back
    // with a member who came back.
    let odd = [1_531, 11_129, 15_711].into_iter().filter(|_| enough);
    for seed in seeds.chain(odd) {
        let mut draws = Draws(seed);
        let mut s = scene();
        let owner = &person(1);
        let (attach, manage) = (Permissions::ATTACH_FILES, Permissions::MANAGE_MESSAGES);
        s.at_split.by(owner, proven_invite(b"open"));
        s.at_split.by(owner, community_copies(&["c.example"], &[]));
        let keys = s.at_split.by(owner, role("Keys", manage)).sequence;
        let admin = s
            .at_split
            .by(owner, role("Admin", Permissions::ALL))
            .sequence;
        for position in [3, 4] {
            let up = PbChange::MoveRole(pb::MoveRole {
                role: admin,
                position,
            });
            let _ = s.at_split.try_by(owner, up);
        }
        s.at_split.by(owner, set_roles(&s.people[2], &[admin]));
        for who in 3..6 {
            let all = [s.regular, keys];
            if draws.any(3) > 0 {
                s.at_split.by(owner, set_roles(&s.people[who], &all));
            }
        }
        let target = pb::set_overwrite::Target::Channel(s.channel);
        let allows =
            |role: Id, allow| overwrite(target, Subject::Role(role), allow, Permissions::NONE);
        s.at_split
            .by(owner, allows(s.regular, attach.union(manage)));
        let roles = [s.regular, keys];
        // Somebody takes or gives something, or tries to.
        let step = |s: &Scene, log: &mut Log, draws: &mut Draws| {
            let who = &s.people[3 + draws.any(3)];
            let by = match draws.any(8) {
                0 | 1 => owner,
                2..5 => &s.people[2],
                5 | 6 => &s.people[1],
                _ => who,
            };
            let role = roles[draws.any(2)];
            let some = [Permissions::NONE, attach, manage, attach.union(manage)];
            let change = match draws.any(12) {
                0..5 => {
                    let all = [vec![], vec![roles[0]], vec![roles[1]], roles.to_vec()];
                    set_roles(who, &all[draws.any(4)])
                }
                5 => permits(role, some[draws.any(4)]),
                6 => allows(role, some[draws.any(4)]),
                7 => kick(who),
                8 => ban(who),
                9 => unban(who),
                _ => {
                    let out = |i: &usize| !log.state.is_member(&s.people[*i].id());
                    let Some(out) = (3..6).find(out) else {
                        return;
                    };
                    let who = &s.people[out];
                    if draws.any(2) == 0 {
                        s.tries(log, by, unban(who));
                    }
                    let joins = proven_join(log, who, b"open");
                    s.tries(log, who, joins);
                    return;
                }
            };
            s.tries(log, by, change);
        };
        // What the server that takes over decides of those with rights.
        let demotes = |s: &Scene, log: &mut Log, draws: &mut Draws| {
            let (mo, admin) = (&s.people[1], &s.people[2]);
            let until = log.time + 50_000;
            match draws.any(5) {
                0 => {}
                1 => drop(log.by(owner, timeout(admin, until))),
                2 => drop(log.by(owner, set_roles(admin, &[s.staff()]))),
                _ => drop(log.by(owner, set_roles(admin, &[]))),
            }
            match draws.any(4) {
                0 => drop(log.by(owner, timeout(mo, until))),
                1 => drop(log.by(owner, set_roles(mo, &[]))),
                _ => {}
            }
        };
        let second = draws.any(2) == 0;
        let mut judge = Judge::new(&s, &roles);
        let mut first = BTreeMap::new();
        let mut before = Vec::new();
        if second {
            let mut there = s.at_split.clone();
            for _ in 0..2 + draws.any(8) {
                step(&s, &mut there, &mut draws);
            }
            before = after_fork(&there, &s.at_split);
            let base = s.at_split.state.clone();
            first = each_did(&base, &before, 0);
            taken_over_by(&mut s.at_split, owner, "a.example", "b.example", 7);
        }
        let mut story = Vec::new();
        let mut carry =
            |log: &mut Log, by: &Person, judge: Option<&mut Judge>, one: &Signed, did: &Did| {
                let here = log.state.clone();
                log.by(by, carries(std::slice::from_ref(one)));
                let time = log.state.head_time;
                if let Some(judge) = judge {
                    story.push(format!("before: {}", judge.tells(did)));
                    let weighed = judge.weighs(&here, did, time);
                    judge.counts(did.at, weighed, true);
                }
            };
        for one in &before[..draws.any(before.len() + 1) / 2] {
            carry(
                &mut s.at_split,
                owner,
                Some(&mut judge),
                one,
                &first[&entry_hash(one)],
            );
        }
        let start = s.at_split.clone();
        // The side that is lost now, and one of another member's beside it: each
        // carries of the first what it likes.
        let mut sides = Vec::new();
        for real in [true, false] {
            if !real && !second {
                continue;
            }
            let mut there = start.clone();
            if real || draws.any(2) == 0 {
                demotes(&s, &mut there, &mut draws);
            }
            if draws.any(2) == 0 {
                there.time += 60_000;
            }
            for _ in 0..1 + draws.any(if real { 8 } else { 2 }) {
                if real {
                    step(&s, &mut there, &mut draws);
                }
                let left = there.state.left_to_carry(&before).to_vec();
                if draws.any(3) > 0 || !real {
                    for one in &left[..draws.any(left.len() + 1)] {
                        carry(
                            &mut there,
                            &s.people[6],
                            None,
                            one,
                            &first[&entry_hash(one)],
                        );
                    }
                }
            }
            sides.push(after_fork(&there, &start));
        }
        let from = if second { "b.example" } else { "a.example" };
        let mut new = start.clone();
        taken_over_by(&mut new, owner, from, "c.example", 8);
        let base = new.state.failover_base.clone().unwrap();
        let was = new.state.clone();
        demotes(&s, &mut new, &mut draws);
        judge.decides(&was, &new.state);
        let rights = |c: &Community| {
            let may = |i: usize| {
                c.members
                    .get(&s.people[i].id())
                    .map(|m| (&m.roles, m.timeout_until))
            };
            format!("{:?} {:?}", may(1), may(2))
        };
        for (n, side) in sides.iter().enumerate() {
            let all = each_did(&base, side, 1_000 * (n + 1));
            for one in side {
                if draws.any(6) == 0 {
                    let was = new.state.clone();
                    let at = draws.any(3);
                    let who = &s.people[3 + at];
                    s.tries(&mut new, owner, set_roles(who, &roles[..draws.any(3)]));
                    judge.decides(&was, &new.state);
                    let now = new.state.members.get(&who.id()).map(|m| &m.roles);
                    story.push(format!("here {} has {now:?}", at + 3));
                }
                if draws.any(8) == 0 {
                    new.time += 60_000;
                }
                let did = &all[&entry_hash(one)];
                let here = new.state.clone();
                let carries_it = carries(std::slice::from_ref(one));
                if new.try_by(&s.people[6], carries_it).is_err() {
                    // Both sides began with the same.
                    continue;
                }
                let time = new.state.head_time;
                story.push(format!("at {time}, by {}:", rights(&here)));
                let PbChange::LostBranch(part) = &did.change else {
                    story.push(judge.tells(did));
                    let weighed = judge.weighs(&here, did, time);
                    judge.counts(did.at, weighed, true);
                    continue;
                };
                // By what it did there as well.
                story.push(format!("there by {}:", rights(&did.before)));
                let inner = &first[&entry_hash(&part.entries[0])];
                story.push(judge.tells(inner));
                let there = judge.weighs(&did.before, inner, did.after.head_time);
                let came = there.iter().any(|(_, _, may, _)| *may);
                let mut weighed = judge.weighs(&here, inner, time);
                let certain = there.iter().all(|(.., certain)| *certain);
                for now in &mut weighed {
                    let of = there.iter().find(|of| of.0 == now.0);
                    now.2 &= of.map_or(came, |of| of.2);
                    // Not what was gone there already, or from who had come in
                    // since that server took over.
                    let since = did.before.failed_over_at.unwrap_or(0);
                    let stays = |i: usize| {
                        let member = did.before.members.get(&judge.people[i]);
                        member.is_none_or(|m| m.joined_sequence <= since)
                    };
                    let took = judge.has(&did.before, now.0)
                        && match now.0 {
                            Right::Here(i) | Right::Free(i) | Right::Role(i, _) => stays(i),
                            _ => true,
                        };
                    now.3 &= certain && (now.1 || took);
                }
                judge.counts(inner.at, weighed, came);
            }
        }
        let list = listed_before(&new);
        let story = story.join("\n");
        for right in judge.all.clone() {
            let (had, has) = (judge.has(&start.state, right), judge.has(&new.state, right));
            let empty = |of: &BTreeMap<Right, BTreeSet<usize>>| {
                of.get(&right).is_none_or(BTreeSet::is_empty)
            };
            if has {
                assert!(
                    empty(&judge.gone),
                    "{seed}: {right:?} is there again\n{story}"
                );
                given += usize::from(!empty(&judge.perhaps));
                continue;
            }
            let who = match right {
                Right::Here(i) | Right::Free(i) => Some(i),
                Right::Role(i, _) if judge.has(&new.state, Right::Here(i)) => Some(i),
                Right::Role(..) => continue,
                _ => None,
            };
            if !had || judge.here.contains(&right) {
                continue;
            }
            taken += 1;
            if empty(&judge.perhaps) {
                let named = who.map_or(second, |i| list.contains(&judge.people[i]));
                assert!(named, "{seed}: {right:?} is lost by nobody\n{story}");
                listed += 1;
            }
        }
        refused += usize::from(!judge.here.is_empty());
    }
    assert!(
        !enough || taken > 100 && given > 0 && refused > 100 && listed > 0,
        "{taken} {given} {refused} {listed}"
    );
}

/// Random sides, carried in random parts between others that somebody made up
/// around them. With nothing decided here meanwhile it comes to what one part
/// with all of it does, and that to what stands at its end; else whoever is out
/// there is out here, or it is listed, and whoever was let in again is in; and
/// nobody is out, banned or without a role whom nobody put there. People change
/// their keys on both sides, and the community may have been taken over before.
#[test]
fn whatever_the_lost_side_did_its_end_counts() {
    let (mut out, mut back, mut listed, mut twice, mut changed, mut both) = (0, 0, 0, 0, 0, 0);
    let (mut nested, mut kept, mut freed) = (0, 0, 0);
    let few = 0..450;
    let seeds = seeds(few.clone());
    let enough = seeds == few;
    for seed in seeds {
        let mut draws = Draws(seed);
        let mut s = scene();
        let owner = person(1);
        s.at_split.by(&owner, proven_invite(b"open"));
        s.at_split.by(&owner, community_copies(&["c.example"], &[]));
        let mut keys: Vec<(usize, PublicKey)> =
            s.people.iter().map(Person::id).enumerate().collect();
        // Taken over before: some of that side is carried after this split.
        let (mut before, mut end_before) = (Vec::new(), None);
        let second = draws.any(3) == 0;
        if second {
            let mut there = Way {
                log: s.at_split.clone(),
                scene: s.clone(),
            };
            for _ in 0..1 + draws.any(5) {
                there.step(&mut draws, &mut keys);
            }
            before = after_fork(&there.log, &s.at_split);
            end_before = Some(there.log.state);
            taken_over_by(&mut s.at_split, &owner, "a.example", "b.example", 7);
            let part = draws.any(before.len() + 1);
            if part > 0 {
                s.at_split.by(&owner, carries(&before[..part]));
            }
        }
        let mut old = Way {
            log: s.at_split.clone(),
            scene: s.clone(),
        };
        let mut new = old.clone();
        let mut carried_there = false;
        for _ in 0..1 + draws.any(10) {
            old.step(&mut draws, &mut keys);
            let left = old.log.state.left_to_carry(&before).to_vec();
            if !left.is_empty() && draws.any(3) == 0 {
                old.log.by(&owner, carries(&left));
                carried_there = true;
            }
        }
        twice += usize::from(carried_there);
        let real = after_fork(&old.log, &s.at_split);
        if real.is_empty() {
            continue;
        }
        let quiet = draws.any(2) == 0;
        let from = if second { "b.example" } else { "a.example" };
        taken_over_by(&mut new.log, &owner, from, "c.example", 8);
        for who in 1..6 {
            if draws.any(4) == 0 && new.changes_keys(who, 100 + who as u8) {
                keys.push((who, new.scene.people[who].id()));
                changed += 1;
            }
        }
        // Some join here by the key they changed to there, too.
        for who in 1..6 {
            let there = &old.scene.people[who];
            let same = new.scene.people[who].id() == s.people[who].id();
            let here = new.log.state.is_member(&s.people[who].id());
            if there.id() != s.people[who].id() && same && here && draws.any(2) == 0 {
                let joins = proven_join(&new.log, there, b"open");
                both += usize::from(new.log.try_by(there, joins).is_ok());
            }
        }
        let mut whole = new.log.clone();
        whole.by(&owner, carries(&real));
        let mut passed: Vec<Signed> = Vec::new();
        let mut lied = BTreeSet::from([6]);
        let mut since = Vec::new();
        let mut early = false;
        let mut more = draws.any(3);
        while !new.log.state.left_to_carry(&real).is_empty() || more > 0 {
            if new.log.state.left_to_carry(&real).is_empty() {
                more -= 1;
            }
            if draws.any(2) == 0 {
                // On from any place of the real one.
                let mut lies = s.at_split.clone();
                for signed in &real[..draws.any(real.len())] {
                    lies.state.apply(signed).unwrap();
                    lies.entries.push(signed.clone());
                    lies.time = lies.state.head_time;
                }
                lies.time += 1 + draws.any(5) as u64;
                let liar = 3 + draws.any(4);
                let of =
                    |(who, key): &&(usize, PublicKey)| *who == liar && lies.state.is_member(key);
                let key = keys.iter().find(of).map(|(_, key)| *key);
                let known = [&s.people[liar], &old.scene.people[liar]];
                let liar_there = known.into_iter().find(|p| Some(p.id()) == key).cloned();
                if let Some(who) = liar_there {
                    lies.by(&who, PbChange::Leave(pb::Leave {}));
                    // Of the split before, what the real one carried as well.
                    let left = lies.state.left_to_carry(&before).to_vec();
                    let all = old.log.state.left_to_carry(&before).is_empty();
                    if all && !left.is_empty() && draws.any(2) == 0 {
                        let some = 1 + draws.any(left.len());
                        lies.by(&owner, carries(&left[..some]));
                        early = true;
                    }
                    if draws.any(2) == 0 {
                        let back = proven_join(&lies, &who, b"open");
                        let _ = lies.try_by(&who, back);
                    }
                    let side = after_fork(&lies, &s.at_split);
                    // Apps list what of the real one comes along with it too.
                    let left = new.log.state.passed_over(&side, new.log.time + 10);
                    if new.log.try_by(&owner, carries(&side)).is_ok() {
                        lied.insert(liar);
                        passed.extend(left);
                    }
                }
            }
            if !quiet && draws.any(4) == 0 {
                let who = &new.scene.people[1 + draws.any(2)];
                let _ = new.log.try_by(&owner, set_roles(who, &[]));
            }
            if !quiet && draws.any(2) == 0 {
                let from = new.log.entries.len();
                for _ in 0..1 + draws.any(4) {
                    new.step(&mut draws, &mut keys);
                }
                since.extend_from_slice(&new.log.entries[from..]);
            }
            let rest = new.log.state.left_to_carry(&real);
            if rest.is_empty() {
                continue;
            }
            let part = rest[..1 + draws.any(rest.len())].to_vec();
            passed.extend(new.log.state.passed_over(&part, new.log.time + 10));
            new.log.by(&owner, carries(&part));
        }
        // Each entry's change, and whom of these it is about.
        let who_is = |key: &[u8]| {
            keys.iter()
                .find(|(_, k)| k.to_vec() == key)
                .map(|(i, _)| *i)
        };
        let about = |signed: &Signed| {
            let (entry, author) = open_entry(signed).unwrap();
            let change = entry.change.unwrap();
            let whom = match &change {
                PbChange::Kick(k) => who_is(&k.member),
                PbChange::Ban(b) => who_is(&b.member),
                PbChange::Unban(b) => who_is(&b.member),
                PbChange::Timeout(t) => who_is(&t.member),
                PbChange::SetMemberRoles(r) => who_is(&r.member),
                PbChange::Join(_) => who_is(&author.to_vec()),
                _ => None,
            };
            (change, whom)
        };
        let mut inner = Vec::new();
        for signed in &real {
            match about(signed).0 {
                PbChange::LostBranch(part) => inner.extend(part.entries),
                _ => inner.push(signed.clone()),
            }
        }
        passed.retain(|signed| inner.contains(signed));
        let denied = inner
            .iter()
            .any(|signed| matches!(about(signed).0, PbChange::SetOverwrite(o) if o.deny > 0));
        let (then, end, here) = (&s.at_split.state, &old.log.state, &new.log.state);
        // Then nothing here denies anything any more.
        let mut after = new.log.clone();
        after.by(&owner, s.overwrites(Permissions::NONE));
        if quiet {
            let mut passed = passed.iter().map(about);
            // Who was out before the split stays so, and whom they let in.
            let of = |who: usize| keys.iter().filter(move |(i, _)| *i == who);
            let all_here = (1..6).all(|who| of(who).any(|(_, key)| then.is_member(key)));
            let honest = |who: usize| all_here && !lied.contains(&who);
            let honest = passed.find(|(_, who)| who.map_or(all_here, honest));
            // What came of the split before too early may have had its maker out.
            assert!(early || honest.is_none(), "{seed}: {honest:?}");
            let seen = |c: &Community| {
                let mut c = c.clone();
                for who in &lied {
                    c.members
                        .retain(|key, _| who_is(&key.to_vec()) != Some(*who));
                }
                access(&c)
            };
            // A role taken before the real side had it deny something is gone.
            assert!(early || seen(here) == seen(&whole.state), "{seed}");
        }
        nested += usize::from(early);
        let before_listed = listed_before(&new.log);
        for i in 1..6 {
            let mine = || keys.iter().filter(|(who, _)| *who == i).map(|(_, key)| key);
            let member = |c: &Community| {
                let all = mine().filter_map(|key| c.members.get(key));
                all.min_by_key(|m| m.joined_sequence).cloned()
            };
            let banned = |c: &Community| mine().any(|key| c.bans.contains_key(key));
            let decided = since.iter().map(about).any(|(change, who)| {
                let decides = matches!(
                    change,
                    PbChange::Kick(_) | PbChange::Ban(_) | PbChange::Unban(_) | PbChange::Join(_)
                );
                who == Some(i) && decides
            });
            let named = passed.iter().any(|signed| about(signed).1 == Some(i))
                || before_listed
                    .iter()
                    .any(|key| who_is(&key.to_vec()) == Some(i));
            listed += usize::from(named);
            let (was, there, now) = (member(then), member(end), member(here));
            // The other way: only what somebody did puts them there.
            let by = |kinds: fn(&PbChange) -> bool| {
                let all = before.iter().chain(&inner).chain(&since).map(about);
                { all }.any(|(change, who)| who == Some(i) && kinds(&change))
            };
            if was.is_some() && now.is_none() && !lied.contains(&i) {
                let put = by(|c| matches!(c, PbChange::Kick(_) | PbChange::Ban(_)));
                assert!(put, "{seed}: {i} is out by nobody");
            }
            if banned(here) && !banned(then) {
                assert!(by(|c| matches!(c, PbChange::Ban(_))), "{seed}: {i}");
            }
            if let (Some(was), Some(now)) = (&was, &now)
                && !was.roles.is_subset(&now.roles)
                && !lied.contains(&i)
            {
                let took = |c: &PbChange| {
                    use PbChange::{Ban, Kick, SetMemberRoles};
                    matches!(c, SetMemberRoles(_) | Kick(_) | Ban(_))
                };
                assert!(by(took) || i < 3, "{seed}: {i} lost roles");
            }
            if decided {
                continue;
            }
            // In at the end of each real side: whatever was undone there stays so,
            // in whichever order and parts it came.
            let ends = [end_before.as_ref().unwrap_or(then), end];
            if was.is_some() && ends.iter().all(|c| member(c).is_some()) && !lied.contains(&i) {
                assert!(now.is_some() || named, "{seed}: {i} is out though let in");
                assert!(
                    !banned(here) || named,
                    "{seed}: {i} is banned though let in"
                );
                kept += usize::from(early);
            }
            // One banned has no key left to come back with.
            if banned(end) {
                let all = mine().filter(|key| !here.members.contains_key(*key));
                let kept =
                    all.filter(|key| end.retired.contains(*key) || end.bans.contains_key(*key));
                let banned = { kept }.all(|key| here.bans.contains_key(key));
                assert!(banned || named, "{seed}: {i} has a key left");
            }
            match (&was, &there) {
                (_, None) => {
                    out += 1;
                    let joined = early && by(|c| matches!(c, PbChange::Join(_)));
                    assert!(now.is_none() || named || joined, "{seed}: {i} is in");
                }
                (Some(was), Some(there)) if !lied.contains(&i) => {
                    back += usize::from(there.joined_sequence != was.joined_sequence);
                    // What was passed over there counts where another side has it.
                    assert!(now.is_some() || named || early, "{seed}: {i} is out");
                }
                _ => {}
            }
            let same = banned(end) == banned(here) || banned(then) || early && banned(here);
            assert!(same || named, "{seed}: {i}");
            if !quiet {
                continue;
            }
            let (Some(was), Some(there), Some(now)) = (was, there, now) else {
                continue;
            };
            // One that denies something may be kept.
            let denies = |c: &Community| {
                let mut all = c.channels[&s.channel].overwrites.values();
                all.any(|o| !o.deny.is_empty())
            };
            let (denies_here, denies) = (denies(here), denies(end) || denies(then));
            let later = member(&after.state).expect("in before that");
            for role in &was.roles {
                let (there, now) = (there.roles.contains(role), now.roles.contains(role));
                let kept = now && denies_here && *role == s.regular;
                if kept && !there {
                    // Kept for that alone, so gone with it.
                    assert!(!later.roles.contains(role), "{seed}: {i}");
                    freed += 1;
                }
                // What comes back with a role that denied is without it here once
                // that no longer does.
                let went = !now && *role == s.regular && (denied || denies);
                let lied = !now && (lied.contains(&i) || early);
                assert!(there == now || kept || lied || went, "{seed}: {i}");
            }
            assert!(now.roles.is_subset(&was.roles) || second, "{seed}: {i}");
            let time = new.log.time;
            let (there, now) = (there.timeout_until.max(time), now.timeout_until.max(time));
            let more = was.timeout_until > time || lied.contains(&i) || early;
            // Or it is listed, as its maker lost the right to it first.
            let known = now > there && more || now < there && early && !passed.is_empty();
            assert!(now == there || known, "{seed}: {i}");
        }
        if quiet {
            let may = |c: &Community| c.roles[&s.regular].permissions;
            let less = Permissions(may(end).0 & may(then).0);
            // Or it is listed, as its maker lost the right to it first.
            let listed = early && !passed.is_empty();
            let taken = listed || early && may(here).minus(may(end)).is_empty();
            assert!(taken || [may(end), less].contains(&may(here)), "{seed}");
            let set = |c: &Community| {
                let all = c.channels[&s.channel].overwrites.values();
                all.fold(Permissions::NONE, |deny, o| deny.union(o.deny))
            };
            let more = set(end).union(set(then));
            let denied = listed || early && set(end).minus(set(here)).is_empty();
            assert!(denied || [set(end), more].contains(&set(here)), "{seed}");
        }
    }
    assert!(
        !enough
            || out > 150
                && back > 20
                && listed > 5
                && twice > 20
                && changed > 100
                && both > 10
                && nested > 5
                && kept > 10
                && freed > 1,
        "{out} {back} {listed} {twice} {changed} {both} {nested} {kept} {freed}"
    );
}

/// People are who they are whatever key they have, on either side: whoever is
/// taken something and whoever does it.
#[test]
fn a_key_changed_on_one_side_takes_nobody_out_of_what_the_lost_side_did() {
    let s = scene();
    let owner = &s.people[0];
    let (by, whom) = (1, 3);
    for case in 0..16 {
        let mut old = Way {
            log: s.at_split.clone(),
            scene: s.clone(),
        };
        let mut new = Way {
            log: s.taken_over(),
            scene: s.clone(),
        };
        let mut keys = vec![s.people[whom].id()];
        for (nth, who) in [by, whom, by, whom].into_iter().enumerate() {
            let way = if nth < 2 { &mut old } else { &mut new };
            if case >> nth & 1 == 1 {
                assert!(way.changes_keys(who, 100 + nth as u8));
                if who == whom {
                    keys.push(way.scene.people[who].id());
                }
            }
        }
        let (author, there) = (&old.scene.people[by], &old.scene.people[whom]);
        let here = new.scene.people[whom].id();
        let own = |deny| {
            let target = pb::set_overwrite::Target::Channel(s.channel);
            overwrite(target, Subject::Member(there.id()), Permissions::NONE, deny)
        };
        let ends = [
            kick(there),
            ban(there),
            timeout(there, FAR),
            set_roles(there, &[]),
            own(Permissions::SEND_MESSAGES),
        ];
        for (nth, end) in ends.into_iter().enumerate() {
            let mut log = old.log.clone();
            // Only the owner sets what may be done in a channel.
            log.by(if nth == 4 { owner } else { author }, end);
            let lost = after_fork(&log, &s.at_split);
            let mut new = new.clone();
            assert!(new.log.state.passed_over(&lost, new.log.time).is_empty());
            new.log.by(owner, carries(&lost));
            let c = &new.log.state;
            let member = c.members.get(&here);
            match nth {
                0 => assert!(member.is_none(), "{case}"),
                1 => {
                    assert!(member.is_none(), "{case}");
                    let banned = keys.iter().all(|key| c.bans.contains_key(key));
                    assert!(banned, "{case}: not every key");
                }
                2 => assert_eq!(member.unwrap().timeout_until, FAR, "{case}"),
                3 => assert!(member.unwrap().roles.is_empty(), "{case}"),
                _ => {
                    let set = &c.channels[&s.channel].overwrites;
                    let deny = set[&Subject::Member(here)].deny;
                    assert_eq!(deny, Permissions::SEND_MESSAGES, "{case}");
                }
            }
            // Taken back there, it is as it was.
            let undo = match nth {
                0 => continue,
                1 => unban(there),
                2 => timeout(there, 0),
                3 => set_roles(there, &[s.regular]),
                _ => own(Permissions::NONE),
            };
            let from = log.entries.len();
            log.by(if nth == 4 { owner } else { author }, undo);
            if nth == 1 {
                log.by(author, invite_for(b"again", there));
                log.by(there, join(there, b"again"));
            }
            new.log.by(owner, carries(&log.entries[from..]));
            let c = &new.log.state;
            assert!(c.is_member(&here) && c.bans.is_empty(), "{case} {nth}");
            assert_eq!(c.members[&here].timeout_until, 0);
            assert_eq!(c.channels[&s.channel].overwrites.len(), 0);
        }
    }
}

/// What two sides did to somebody stands as long as one of it does, and a
/// time-out also for who was out just then.
#[test]
fn a_side_made_up_around_a_removal_or_a_time_out_ends_neither() {
    let mut s = scene();
    s.at_split.by(&person(1), proven_invite(b"open"));
    let (owner, eve) = (&s.people[0], &s.people[6]);
    let leaves = s.side(vec![(6, PbChange::Leave(pb::Leave {}))]);
    let comes_back = s_more_of(&s, &leaves, eve, |log| proven_join(log, eve, b"open"));
    for (nth, real) in [kick(eve), timeout(eve, FAR), ban(eve)]
        .into_iter()
        .enumerate()
    {
        let real = s.side(vec![(1, real)]);
        let mut new = s.taken_over();
        new.by(owner, carries(&leaves));
        new.by(owner, carries(&real));
        new.by(owner, carries(&comes_back[1..]));
        let c = &new.state;
        match nth {
            1 => assert_eq!(c.members[&eve.id()].timeout_until, FAR),
            _ => assert!(!c.is_member(&eve.id()), "{nth}"),
        }
        // Nor before they came in by another way.
        if nth == 1 {
            let mut new = s.taken_over();
            new.by(owner, carries(&leaves));
            new.by(owner, carries(&real));
            let back = proven_join(&new, eve, b"open");
            let back = new.next(&eve.key, back);
            assert!(new.state.check_new(&back).is_err());
        }
    }
}

/// `side` with one entry more, `change` by `by`.
fn s_more_of(
    s: &Scene,
    side: &[Signed],
    by: &Person,
    change: impl Fn(&Log) -> PbChange,
) -> Vec<Signed> {
    let mut old = s.at_split.clone();
    for signed in side {
        old.state.apply(signed).unwrap();
        old.entries.push(signed.clone());
    }
    old.time += 1_000;
    let change = change(&old);
    old.by(by, change);
    after_fork(&old, &s.at_split)
}

/// Whoever may only remove people lifts no ban.
#[test]
fn a_ban_there_ends_only_by_an_unban_here() {
    let s = scene();
    let (owner, dave) = (&s.people[0], &s.people[4]);
    let lost = s.side(vec![(1, ban(dave))]);
    for unbans in [false, true] {
        let mut new = s.taken_over();
        new.by(owner, if unbans { ban(dave) } else { kick(dave) });
        if unbans {
            new.by(owner, unban(dave));
        }
        new.by(owner, invite_for(b"back", dave));
        new.by(dave, join(dave, b"back"));
        assert_eq!(
            new.state.passed_over(&lost, new.time).len(),
            usize::from(unbans)
        );
        new.by(owner, carries(&lost));
        assert_eq!(new.state.is_member(&dave.id()), unbans);
        assert_eq!(new.state.bans.contains_key(&dave.id()), !unbans);
    }
}

/// Banned here again after the lost side's ban was carried: its unban, carried
/// after that, lifts that no more, by whichever key the ban here names.
#[test]
fn a_ban_made_here_since_outlasts_an_unban_there() {
    let s = scene();
    let (owner, dave) = (&s.people[0], &s.people[4]);
    let lost = s.side(vec![(1, ban(dave)), (1, unban(dave))]);
    for own in [false, true] {
        let mut new = s.taken_over();
        new.by(owner, carries(&lost[..1]));
        if own {
            new.by(owner, ban(dave));
        }
        new.by(owner, carries(&lost[1..]));
        assert_eq!(new.state.bans.contains_key(&dave.id()), own);
    }
    let mut old = Way {
        log: s.at_split.clone(),
        scene: s.clone(),
    };
    assert!(old.changes_keys(4, 90));
    let keys = [dave.clone(), old.scene.people[4].clone()];
    old.log.by(&s.people[1], ban(&keys[1]));
    old.log.by(&s.people[1], unban(&keys[1]));
    let lost = after_fork(&old.log, &s.at_split);
    for own in [None, Some(0), Some(1)] {
        let mut new = s.taken_over();
        new.by(owner, carries(&lost[..2]));
        if let Some(named) = own {
            new.by(owner, ban(&keys[named]));
        }
        new.by(owner, carries(&lost[2..]));
        let banned = keys
            .each_ref()
            .map(|who| new.state.bans.contains_key(&who.id()));
        assert_eq!(banned, [own.is_some(); 2], "{own:?}");
    }
}

/// An invite that is over here lets nobody back, and one that does is used.
#[test]
fn coming_back_there_uses_the_invite_here() {
    let mut s = scene();
    s.at_split.by(
        &person(1),
        PbChange::CreateInvite(pb::CreateInvite {
            code_hash: invite_code_hash(b"once").to_vec(),
            max_uses: 1,
            code_key: invite_code_key(b"once").public().to_vec(),
            ..Default::default()
        }),
    );
    let (owner, eve, frank) = (&s.people[0], &s.people[6], person(9));
    let left = s.side(vec![(6, PbChange::Leave(pb::Leave {}))]);
    let lost = s_more_of(&s, &left, eve, |log| proven_join(log, eve, b"once"));
    let uses = |c: &Community| c.invites[&invite_code_hash(b"once")].uses;
    let mut new = s.taken_over();
    new.by(owner, carries(&lost[..1]));
    let mut used = new.clone();
    new.by(owner, carries(&lost[1..]));
    assert!(new.state.is_member(&eve.id()));
    assert_eq!(uses(&new.state), 1);
    let comes = |log: &Log| proven_join(log, &frank, b"once");
    assert!(new.try_by(&frank, comes(&new.clone())).is_err());
    used.by(&frank, comes(&used.clone()));
    used.by(owner, carries(&lost[1..]));
    assert!(!used.state.is_member(&eve.id()));
    assert_eq!(uses(&used.state), 1);
}

/// What was carried of one split at a server that failed in its turn doesn't
/// hold up what else was done there.
#[test]
fn a_side_that_carried_one_before_it_is_carried_whole() {
    let mut s = scene();
    let owner = &person(1);
    s.at_split.by(owner, community_copies(&["c.example"], &[]));
    let (carol, dave) = (s.people[3].clone(), s.people[4].clone());
    let first = s.side(vec![(1, ban(&dave)), (1, kick(&carol))]);
    taken_over_by(&mut s.at_split, owner, "a.example", "b.example", 7);
    s.at_split.by(owner, carries(&first[..1]));
    let second = s.side(vec![
        (0, carries(&first[1..])),
        (1, timeout(&s.people[5], FAR)),
        (2, unban(&dave)),
    ]);
    let mut new = s.at_split.clone();
    taken_over_by(&mut new, owner, "b.example", "c.example", 8);
    assert!(new.state.passed_over(&second, new.time).is_empty());
    for entry in &second {
        new.by(owner, carries(std::slice::from_ref(entry)));
    }
    let c = &new.state;
    assert!(!c.is_member(&carol.id()) && c.left_to_carry(&second).is_empty());
    assert_eq!(c.members[&s.people[5].id()].timeout_until, FAR);
    let mut again = Community::found(&new.entries[0]).unwrap().0;
    for signed in &new.entries[1..] {
        again.apply(signed).unwrap();
    }
    assert_eq!(access(&again), access(c));
}

/// Who is here by the key they had and by the one they changed to there is
/// taken by both.
#[test]
fn one_who_is_here_by_two_keys_is_taken_by_each() {
    let mut s = scene();
    let owner = &person(1);
    s.at_split.by(owner, proven_invite(b"open"));
    let mo = s.people[1].clone();
    let role = s.at_split.state.members[&mo.id()].roles.clone();
    for nth in 0..6 {
        let mut old = Way {
            log: s.at_split.clone(),
            scene: s.clone(),
        };
        assert!(old.changes_keys(1, 90));
        let other = old.scene.people[1].clone();
        let mut new = s.taken_over();
        new.by(&other, proven_join(&new, &other, b"open"));
        let change = match nth {
            0 => kick(&other),
            1 => ban(&other),
            2 => timeout(&other, FAR),
            3 => set_roles(&other, &[]),
            // Of a key given up, it takes nobody there either.
            4 => ban(&mo),
            _ => {
                old.log.by(&other, kick(&s.people[4]));
                PbChange::Leave(pb::Leave {})
            }
        };
        let by = if nth == 5 { &other } else { owner };
        old.log.by(by, change);
        let lost = after_fork(&old.log, &s.at_split);
        assert!(new.state.passed_over(&lost, new.time).is_empty(), "{nth}");
        new.by(owner, carries(&lost));
        let c = &new.state;
        let keys = [mo.id(), other.id()];
        let here = keys.map(|key| c.members.get(&key));
        match nth {
            0 | 1 | 5 => assert_eq!(here.map(|m| m.is_some()), [false; 2], "{nth}"),
            2 => assert_eq!(here.map(|m| m.unwrap().timeout_until), [FAR; 2]),
            3 => assert!(here.iter().all(|m| m.unwrap().roles.is_empty())),
            _ => assert_eq!(here[0].unwrap().roles, role),
        }
        let banned = keys.map(|key| c.bans.contains_key(&key));
        assert_eq!(banned, [nth == 1; 2], "{nth}");
        assert_eq!(c.is_member(&s.people[4].id()), nth != 5);
    }
}

/// Somebody removed here and let in by the key they changed to there stays,
/// whether that change was carried before or comes with the removal.
#[test]
fn one_let_in_again_by_their_new_key_stays() {
    let s = scene();
    let (owner, carol) = (&s.people[0], &s.people[3]);
    for first in [0, 1] {
        let mut old = Way {
            log: s.at_split.clone(),
            scene: s.clone(),
        };
        assert!(old.changes_keys(3, 90));
        let other = old.scene.people[3].clone();
        old.log.by(&s.people[1], kick(&other));
        let lost = after_fork(&old.log, &s.at_split);
        let mut new = s.taken_over();
        if first > 0 {
            new.by(owner, carries(&lost[..first]));
        }
        new.by(owner, kick(carol));
        new.by(owner, invite_for(b"back", &other));
        new.by(&other, join(&other, b"back"));
        let rest = &lost[first..];
        assert_eq!(new.state.passed_over(rest, new.time), lost[1..]);
        new.by(owner, carries(rest));
        assert!(new.state.is_member(&other.id()), "{first}");
        let kicks = open_entry(&lost[1]).unwrap().0.change.unwrap();
        assert!(new.state.outweighed(&kicks));
    }
}

/// What a side carried of the split before without its counting there is not
/// used up by that.
#[test]
fn a_made_up_side_uses_up_nothing_of_the_split_before() {
    let mut s = scene();
    let owner = &person(1);
    s.at_split.by(owner, proven_invite(b"open"));
    s.at_split.by(owner, community_copies(&["c.example"], &[]));
    let (mo, dave, eve) = (
        s.people[1].clone(),
        s.people[4].clone(),
        s.people[6].clone(),
    );
    let powers = Permissions::MANAGE_ROLES;
    let chief = s.at_split.by(owner, role("Chief", powers)).sequence;
    let up = PbChange::MoveRole(pb::MoveRole {
        role: chief,
        position: 3,
    });
    s.at_split.by(owner, up);
    s.at_split.by(owner, set_roles(&s.people[5], &[chief]));
    let first = s.side(vec![
        (1, kick(&eve)),
        (1, ban(&dave)),
        (1, set_roles(&s.people[3], &[])),
    ]);
    taken_over_by(&mut s.at_split, owner, "a.example", "b.example", 7);
    let real = s.side(vec![(0, carries(&first))]);
    for nth in 0..2 {
        let mut old = s.at_split.clone();
        if nth == 0 {
            old.by(&eve, PbChange::Leave(pb::Leave {}));
            old.by(owner, carries(&first));
            old.by(&eve, proven_join(&old, &eve, b"open"));
        } else {
            old.by(&s.people[5], set_roles(&mo, &[]));
            old.by(owner, carries(&first));
        }
        let made_up = after_fork(&old, &s.at_split);
        let mut new = s.at_split.clone();
        taken_over_by(&mut new, owner, "b.example", "c.example", 8);
        new.by(owner, set_roles(&s.people[5], &[]));
        new.by(&s.people[5], carries(&made_up));
        new.by(&s.people[5], carries(&real));
        let c = &new.state;
        assert!(!c.is_member(&eve.id()), "{nth}");
        assert!(
            !c.is_member(&dave.id()) && c.bans.contains_key(&dave.id()),
            "{nth}"
        );
        assert!(c.members[&s.people[3].id()].roles.is_empty(), "{nth}");
    }
}

/// What two took apart from each other comes back once both are undone, in
/// whatever order they were carried.
#[test]
fn what_two_entries_took_stays_until_both_are_undone() {
    let mut s = scene();
    let owner = &person(1);
    s.at_split.by(owner, proven_invite(b"open"));
    s.at_split.by(owner, community_copies(&["c.example"], &[]));
    let [carol, dave, eric, eve] = [3, 4, 5, 6].map(|i| s.people[i].clone());
    let none = Permissions::NONE;
    let takes = || {
        vec![
            (0, set_roles(&dave, &[])),
            (0, permits(s.regular, none)),
            (0, s.overwrites(Permissions::SEND_MESSAGES)),
            (0, timeout(&eric, FAR)),
            (0, kick(&carol)),
        ]
    };
    let first = s.side(takes());
    let mut old = s.at_split.clone();
    taken_over_by(&mut old, owner, "a.example", "b.example", 7);
    let base = old.clone();
    for (_, change) in takes() {
        old.by(&s.people[0], change);
    }
    let took = after_fork(&old, &base).len();
    let had = base.state.roles[&s.regular].permissions;
    old.by(owner, permits(s.regular, had));
    old.by(owner, s.overwrites(none));
    old.by(owner, set_roles(&dave, &[s.regular]));
    old.by(owner, timeout(&eric, 0));
    old.by(&carol, proven_join(&old, &carol, b"open"));
    let undone = after_fork(&old, &base);
    old.by(owner, carries(&first));
    let real = after_fork(&old, &base);
    let mut made_up = base.clone();
    made_up.by(&eve, PbChange::Leave(pb::Leave {}));
    made_up.by(owner, carries(&first));
    let made_up = after_fork(&made_up, &base);
    let mut new = base.clone();
    taken_over_by(&mut new, owner, "b.example", "c.example", 8);
    let mut one = new.clone();
    one.by(owner, carries(&undone));
    assert_eq!(one.state.roles[&s.regular].permissions, had);
    assert!(one.state.is_member(&carol.id()));
    new.by(owner, carries(&real[..took]));
    new.by(owner, carries(&made_up));
    new.by(owner, carries(&real[took..]));
    let c = &new.state;
    assert_eq!(c.roles[&s.regular].permissions, none);
    let denies = c.channels[&s.channel].overwrites.values();
    assert_eq!(
        denies.fold(none, |all, o| all.union(o.deny)),
        Permissions::SEND_MESSAGES
    );
    assert!(!c.is_member(&carol.id()));
    assert_eq!(c.members[&eric.id()].timeout_until, FAR);
    assert!(c.members[&dave.id()].roles.is_empty());
}

/// A role that denied something was kept where it was to be taken, and is
/// taken here as there once it denies nothing more; and who comes back by the
/// split before is still timed out by what came after it there.
#[test]
fn what_a_side_carried_of_the_split_before_takes_what_it_took_there() {
    let mut s = scene();
    let owner = &person(1);
    s.at_split.by(owner, proven_invite(b"open"));
    s.at_split.by(owner, community_copies(&["c.example"], &[]));
    let dave = s.people[4].clone();
    let mut old = s.at_split.clone();
    old.by(owner, s.overwrites(Permissions::SEND_MESSAGES));
    old.by(owner, set_roles(&dave, &[]));
    old.by(owner, s.overwrites(Permissions::NONE));
    let eric = s.people[5].clone();
    old.by(owner, kick(&eric));
    old.by(&eric, proven_join(&old, &eric, b"open"));
    let first = after_fork(&old, &s.at_split);
    taken_over_by(&mut s.at_split, owner, "a.example", "b.example", 7);
    let second = s.side(vec![(1, timeout(&eric, FAR)), (0, carries(&first))]);
    let mut new = s.at_split.clone();
    taken_over_by(&mut new, owner, "b.example", "c.example", 8);
    new.by(owner, carries(&second));
    let c = &new.state;
    assert!(c.members[&dave.id()].roles.is_empty());
    assert_eq!(c.members[&eric.id()].timeout_until, FAR);
}

/// Whom a side took something by the key they had, it takes it by the one they
/// changed to there as well, though that is learned of later.
#[test]
fn a_change_of_keys_carried_later_takes_as_much() {
    let mut s = scene();
    let owner = &person(1);
    s.at_split.by(owner, proven_invite(b"open"));
    let mo = s.people[1].clone();
    for nth in 0..2 {
        let mut old = Way {
            log: s.at_split.clone(),
            scene: s.clone(),
        };
        let until = |until| timeout(&mo, until);
        old.log.by(owner, until(FAR));
        assert!(old.changes_keys(1, 90));
        let other = old.scene.people[1].clone();
        if nth == 1 {
            old.log.by(owner, timeout(&other, 0));
        }
        let lost = after_fork(&old.log, &s.at_split);
        let mut new = s.taken_over();
        new.by(&other, proven_join(&new, &other, b"open"));
        for one in &lost {
            new.by(owner, carries(std::slice::from_ref(one)));
        }
        let here = [&mo, &other].map(|who| new.state.members[&who.id()].timeout_until);
        assert_eq!(here, [if nth == 0 { FAR } else { 0 }; 2]);
    }
}

/// What a side carried of a side that had carried one itself no longer says
/// what it did, and holds up nothing else of that side; and nothing piles up.
#[test]
fn after_many_takeovers_what_a_side_did_itself_counts_and_nothing_piles_up() {
    let mut s = scene();
    let owner = &person(1);
    let all = ["c.example", "d.example", "e.example", "f.example"];
    s.at_split.by(owner, community_copies(&all, &[]));
    let first = s.side(vec![(1, kick(&s.people[6]))]);
    taken_over_by(&mut s.at_split, owner, "a.example", "b.example", 7);
    let second = s.side(vec![(0, carries(&first))]);
    taken_over_by(&mut s.at_split, owner, "b.example", "c.example", 8);
    let third = s.side(vec![(0, carries(&second)), (1, ban(&s.people[4]))]);
    taken_over_by(&mut s.at_split, owner, "c.example", "d.example", 9);
    assert!(s.at_split.state.narrowed_by_lost(&third).is_ok());
    s.at_split.by(owner, carries(&third));
    assert!(s.at_split.state.bans.contains_key(&s.people[4].id()));
    fn states(c: &Community) -> usize {
        let ends = c.carried.iter().flat_map(|carried| carried.states());
        let base = c.failover_base.iter().map(|base| &**base);
        1 + base.chain(ends).map(states).sum::<usize>()
    }
    let mut most = Vec::new();
    for (nth, (from, to)) in [("d", "e"), ("e", "f"), ("f", "e"), ("e", "f"), ("f", "e")]
        .into_iter()
        .enumerate()
    {
        let lost = s.side(vec![(0, timeout(&s.people[5], FAR + nth as u64))]);
        let (from, to) = (format!("{from}.example"), format!("{to}.example"));
        taken_over_by(&mut s.at_split, owner, &from, &to, 10 + nth as u64);
        s.at_split.by(owner, carries(&lost));
        most.push(states(&s.at_split.state));
    }
    assert!(most.iter().all(|n| *n <= 7), "{most:?}");
}

/// What followed on a part no longer known, on a side that is carried after two
/// more takeovers, holds up nothing.
#[test]
fn what_followed_on_a_part_no_longer_known_holds_up_nothing() {
    for nth in 0..4 {
        let mut s = scene();
        let owner = &person(1);
        s.at_split.by(owner, proven_invite(b"open"));
        s.at_split
            .by(owner, community_copies(&["c.example", "d.example"], &[]));
        let [dave, eve] = [4, 6].map(|i| s.people[i].clone());
        let (by, takes) = match nth {
            0 => (6, PbChange::Leave(pb::Leave {})),
            1 => (0, kick(&eve)),
            2 => (0, ban(&eve)),
            _ => (0, timeout(&eve, FAR)),
        };
        let first = s.side(vec![(by, takes)]);
        taken_over_by(&mut s.at_split, owner, "a.example", "b.example", 7);
        let mut old = s.at_split.clone();
        old.by(&eve, carries(&first));
        let undo = |old: &mut Log| match nth {
            0 | 1 => old.by(&eve, proven_join(old, &eve, b"open")),
            2 => old.by(owner, unban(&eve)),
            _ => old.by(owner, timeout(&eve, 0)),
        };
        undo(&mut old);
        let second = after_fork(&old, &s.at_split);
        taken_over_by(&mut s.at_split, owner, "b.example", "c.example", 8);
        let mut old = s.at_split.clone();
        old.by(&eve, carries(&second));
        if nth == 2 {
            old.by(&eve, proven_join(&old, &eve, b"open"));
        }
        old.by(owner, kick(&eve));
        old.by(&eve, proven_join(&old, &eve, b"open"));
        old.by(owner, ban(&eve));
        old.by(owner, ban(&dave));
        // What its author may not do there isn't said to have been done.
        let refused = old.next(&s.people[3].key, kick(&s.people[5]));
        let mut third = after_fork(&old, &s.at_split);
        third.push(refused.clone());
        taken_over_by(&mut s.at_split, owner, "c.example", "d.example", 9);
        let held = s.at_split.state.narrowed_by_lost(&third).unwrap().unwrap();
        let mut whole = s.at_split.clone();
        whole.by(owner, carries(&third));
        for entry in &third {
            s.at_split.by(owner, carries(std::slice::from_ref(entry)));
        }
        for c in [&held, &whole.state, &s.at_split.state] {
            for who in [&dave, &eve] {
                assert!(!c.is_member(&who.id()), "{nth}");
                assert!(c.bans.contains_key(&who.id()), "{nth}");
            }
            assert!(!c.inexact);
            assert!(c.left_out(&refused), "{nth}");
            assert!(!c.left_out(&third[0]));
        }
    }
}

/// Only others' removal here and being let in after it speak against a removal
/// there: not that somebody went by themselves, nor a second key of theirs.
#[test]
fn who_goes_and_comes_back_by_themselves_stays_no_longer() {
    let mut s = scene();
    let owner = &person(1);
    s.at_split.by(owner, proven_invite(b"open"));
    let (mo, eve) = (s.people[1].clone(), s.people[6].clone());
    let real = s.side(vec![(0, kick(&eve)), (0, kick(&mo))]);
    let mut new = s.taken_over();
    new.by(
        &eve,
        carries(&s.side(vec![(6, PbChange::Leave(pb::Leave {}))])),
    );
    new.by(&eve, proven_join(&new, &eve, b"open"));
    let mut changes = Way {
        log: s.at_split.clone(),
        scene: s.clone(),
    };
    assert!(changes.changes_keys(1, 90));
    let other = changes.scene.people[1].clone();
    new.by(&other, proven_join(&new, &other, b"open"));
    let mut old = s.at_split.clone();
    old.by(&other, proven_join(&old, &other, b"open"));
    old.by(&other, PbChange::Leave(pb::Leave {}));
    new.by(&mo, carries(&after_fork(&old, &s.at_split)));
    new.by(&other, proven_join(&new, &other, b"open"));
    new.by(&mo, carries(&after_fork(&changes.log, &s.at_split)));
    assert!(new.state.passed_over(&real, new.time).is_empty());
    new.by(owner, carries(&real));
    for who in [&eve, &mo, &other] {
        assert!(!new.state.is_member(&who.id()));
    }
}

/// Whose identity is disputed goes by their own statements, whoever enters
/// them: that speaks against no removal there either.
#[test]
fn who_goes_by_a_dispute_and_comes_back_stays_no_longer() {
    for by_another in [false, true] {
        let mut s = scene();
        let owner = &person(1);
        s.at_split.by(owner, proven_invite(b"open"));
        let (carol, eve) = (s.people[3].clone(), s.people[6].clone());
        let real = s.side(vec![(0, kick(&eve))]);
        let mut old = s.at_split.clone();
        let author = if by_another { &carol } else { &eve };
        for seed in [90, 91] {
            let next = RecoveryKey::from_seed([seed; 32]);
            let statement = sign_recovery_change(&eve.recovery, eve.id(), next.public(), old.time);
            let change = PbChange::ChangeRecovery(pb::ChangeRecovery {
                statement: Some(statement),
            });
            old.by(author, change);
        }
        assert!(!old.state.is_member(&eve.id()));
        let mut new = s.taken_over();
        new.by(&carol, carries(&after_fork(&old, &s.at_split)));
        if !new.state.is_member(&eve.id()) {
            new.by(&eve, proven_join(&new, &eve, b"open"));
        }
        new.by(owner, carries(&real));
        assert!(!new.state.is_member(&eve.id()), "{by_another}");
    }
    let mut s = scene();
    let owner = &person(1);
    s.at_split.by(owner, proven_invite(b"open"));
    let eve = s.people[6].clone();
    let real = s.side(vec![(0, kick(&eve))]);
    let mut old = s.at_split.clone();
    let mut author = SigningKey::from_seed(&eve.key.to_seed());
    for seed in [90, 91] {
        let key = SigningKey::from_seed(&[seed; 32]);
        let statement = sign_rotation(&eve.recovery, eve.id(), key.public(), old.time);
        let change = rotate(statement, eve.document_by(&key, 1));
        old.try_key(&author, change).unwrap();
        author = key;
    }
    let mut new = s.taken_over();
    new.by(&eve, carries(&after_fork(&old, &s.at_split)));
    assert!(!new.state.is_member(&eve.id()));
    new.by(&eve, proven_join(&new, &eve, b"open"));
    new.by(owner, carries(&real));
    assert!(!new.state.is_member(&eve.id()));
}

/// What had been given back before the split before isn't given again where
/// another side carried alone what took it: it is listed, whichever came first,
/// until it is done.
#[test]
fn what_had_been_given_back_before_the_split_before_is_listed() {
    let s = scene();
    let dave = &s.people[4];
    let who = dave.id();
    let regular = BTreeSet::from([s.regular]);
    let cases = [
        (vec![ban(dave)], Some(unban(dave)), Given::Unban(who)),
        (
            vec![kick(dave), ban(dave)],
            Some(unban(dave)),
            Given::Unban(who),
        ),
        (vec![kick(dave)], None, Given::Join(who)),
        (
            vec![set_roles(dave, &[])],
            Some(set_roles(dave, &[s.regular])),
            Given::Roles(who, regular),
        ),
    ];
    for (nth, (takes, gives, given)) in cases.into_iter().enumerate() {
        let mut s = s.clone();
        let owner = &person(1);
        s.at_split.by(owner, permits(s.staff(), Permissions::ALL));
        s.at_split.by(owner, proven_invite(b"open"));
        s.at_split.by(owner, community_copies(&["c.example"], &[]));
        let [mo, dave, eve] = [1, 4, 6].map(|i| s.people[i].clone());
        let mut old = s.at_split.clone();
        let several = takes.len();
        for takes in takes {
            old.by(&mo, takes);
        }
        if let Some(gives) = gives.clone() {
            old.by(owner, gives);
        }
        if !old.state.is_member(&who) {
            old.by(&dave, proven_join(&old, &dave, b"open"));
        }
        let first = after_fork(&old, &s.at_split);
        taken_over_by(&mut s.at_split, owner, "a.example", "b.example", 7);
        let made_up = s.side(vec![(6, carries(&first[..several]))]);
        // Who had taken it could not at the server between.
        let until = s.at_split.time + 50_000;
        let real = s.side(vec![(0, timeout(&mo, until)), (0, carries(&first))]);
        let mut base = s.at_split.clone();
        taken_over_by(&mut base, owner, "b.example", "c.example", 8);
        for real_first in [false, true] {
            let mut new = base.clone();
            if real_first {
                new.by(&eve, carries(&real));
                assert!(new.state.given_before(&new.entries).is_empty(), "{nth}");
                new.time = until + 1_000;
            }
            new.by(&eve, carries(&made_up));
            let alone = new.state.given_before(&new.entries);
            if !real_first {
                // Nothing tells yet that it was undone.
                assert!(alone.is_empty(), "{nth}");
                new.by(&eve, carries(&real));
            }
            let list = |log: &Log| -> Vec<Given> {
                let all = log.state.given_before(&log.entries).into_iter();
                all.map(|(_, given)| given).collect()
            };
            assert_eq!(
                list(&new),
                std::slice::from_ref(&given),
                "{nth} {real_first}"
            );
            if let Some(gives) = &gives {
                new.by(owner, gives.clone());
            }
            if !new.state.is_member(&who) {
                new.by(&dave, proven_join(&new, &dave, b"open"));
            }
            assert_eq!(list(&new), [], "{nth} {real_first}");
        }
    }
}

/// Somebody forgiven there and removed again after it stays out, and so does one
/// whom something here decided about since.
#[test]
fn what_was_undone_there_undoes_nothing_later() {
    let mut s = scene();
    let owner = &person(1);
    s.at_split.by(owner, proven_invite(b"open"));
    s.at_split.by(owner, community_copies(&["c.example"], &[]));
    let [mo, dave, eve] = [1, 4, 6].map(|i| s.people[i].clone());
    let mut old = s.at_split.clone();
    old.by(&mo, kick(&dave));
    old.by(&dave, proven_join(&old, &dave, b"open"));
    old.by(&mo, kick(&dave));
    let first = after_fork(&old, &s.at_split);
    taken_over_by(&mut s.at_split, owner, "a.example", "b.example", 7);
    let until = s.at_split.time + 50_000;
    let real = s.side(vec![(0, timeout(&mo, until)), (0, carries(&first))]);
    let made_up = s.side(vec![(6, carries(&first))]);
    let once = s.side(vec![(6, carries(&first[..1]))]);
    let mut base = s.at_split.clone();
    taken_over_by(&mut base, owner, "b.example", "c.example", 8);
    let mut new = base.clone();
    new.by(&eve, carries(&real));
    new.time = until + 1_000;
    let mut decided = new.clone();
    new.by(&eve, carries(&made_up));
    assert!(!new.state.is_member(&dave.id()));
    decided.by(owner, ban(&dave));
    decided.by(&eve, carries(&once));
    assert!(!decided.state.is_member(&dave.id()));
    assert!(decided.state.bans.contains_key(&dave.id()));
}

/// What the side itself had given back is no longer left to take, whether it is
/// carried whole or in parts.
#[test]
fn what_a_side_gave_back_itself_is_not_still_taken() {
    let mut s = scene();
    let owner = &person(1);
    let (mo, carol) = (s.people[1].clone(), s.people[3].clone());
    s.at_split.by(owner, permits(s.staff(), Permissions::ALL));
    let had = s.at_split.state.roles[&s.regular].permissions;
    let send = Permissions::SEND_MESSAGES;
    let none = Permissions::NONE;
    let takes = [
        permits(s.regular, none),
        set_roles(&carol, &[]),
        s.overwrites(send),
    ];
    let gives = [
        permits(s.regular, had),
        set_roles(&carol, &[s.regular]),
        s.overwrites(none),
    ];
    for (takes, gives) in takes.into_iter().zip(gives) {
        let lost = s.side(vec![(1, takes.clone()), (0, gives), (1, takes.clone())]);
        let mut new = s.taken_over();
        new.by(owner, set_roles(&mo, &[]));
        let still =
            |c: &Community, nth: usize| c.still_takes(&entry_hash(&lost[nth]), &takes).is_some();
        let mut whole = new.clone();
        whole.by(owner, carries(&lost[..2]));
        assert!(!still(&whole.state, 0));
        new.by(owner, carries(&lost[..1]));
        assert!(still(&new.state, 0));
        new.by(owner, carries(&lost[1..2]));
        assert!(!still(&new.state, 0));
        new.by(owner, carries(&lost[2..]));
        assert!(!still(&new.state, 0) && still(&new.state, 2));
    }
}

/// Of a category it is the category that is still to change, not a channel that
/// takes its overwrites.
#[test]
fn what_is_still_taken_from_a_category_is_taken_there() {
    use pb::set_overwrite::Target;
    let mut s = scene();
    let owner = &person(1);
    let mo = s.people[1].clone();
    s.at_split.by(owner, permits(s.staff(), Permissions::ALL));
    let private = s.at_split.by(owner, category("Private")).sequence;
    let room = s.at_split.by(owner, channel("room", private)).sequence;
    assert!(s.at_split.state.channels[&room].synced);
    let denies = overwrite(
        Target::Category(private),
        Subject::Role(s.regular),
        Permissions::NONE,
        Permissions::SEND_MESSAGES,
    );
    let lost = s.side(vec![(1, denies.clone())]);
    let mut new = s.taken_over();
    new.by(owner, set_roles(&mo, &[]));
    new.by(owner, carries(&lost));
    let still = new.state.still_takes(&entry_hash(&lost[0]), &denies);
    assert_eq!(still, Some(denies));
}

/// Somebody without the right to it gave a role back there; whoever changed
/// another of that member's roles after it gave nothing back.
#[test]
fn a_change_of_other_roles_gives_none_back() {
    let mut s = scene();
    let owner = &person(1);
    let manage = Permissions::MANAGE_MESSAGES;
    let keys = s.at_split.by(owner, role("Keys", manage)).sequence;
    let [mo, admin, carol] = [1, 2, 3].map(|i| s.people[i].clone());
    let both = [s.regular, keys];
    let all = permits(s.staff(), Permissions::ALL);
    s.at_split.by(owner, set_roles(&carol, &both));
    let base = s.at_split.clone();
    for nth in 0..2 {
        s.at_split = base.clone();
        let more = s
            .at_split
            .by(owner, role("Admin", Permissions::ALL))
            .sequence;
        let up = PbChange::MoveRole(pb::MoveRole {
            role: more,
            position: 3,
        });
        s.at_split.by(owner, up);
        s.at_split.by(owner, set_roles(&admin, &[more]));
        if nth == 1 {
            s.at_split.by(owner, all.clone());
        }
        let lost = s.side(vec![
            (0, set_roles(&carol, &[s.regular])),
            (2, set_roles(&carol, &both)),
            (1, set_roles(&carol, &[keys])),
        ]);
        for parts in [1, 3] {
            let mut new = s.taken_over();
            new.by(owner, set_roles(&admin, &[]));
            for part in lost.chunks(parts) {
                new.by(owner, carries(part));
            }
            assert!(new.state.is_member(&mo.id()));
            assert!(new.state.members[&carol.id()].roles.is_empty(), "{nth}");
        }
    }
}

/// A leave and a join that a side made up around a time-out don't take it off
/// the list; one that came in once it was over does.
#[test]
fn a_time_out_is_left_open_until_it_was_over_there() {
    let mut s = scene();
    s.at_split.by(&person(1), proven_invite(b"open"));
    let (owner, mo, eve) = (&s.people[0], &s.people[1], &s.people[6]);
    for (wait, undone) in [(0, false), (20_000, true)] {
        let until = s.at_split.time + 10_000;
        let mut old = s.at_split.clone();
        old.by(mo, timeout(eve, until));
        old.by(eve, PbChange::Leave(pb::Leave {}));
        old.time += wait;
        old.by(eve, proven_join(&old, eve, b"open"));
        let lost = after_fork(&old, &s.at_split);
        let mut new = s.taken_over();
        new.by(owner, set_roles(mo, &[]));
        for one in &lost {
            new.by(owner, carries(std::slice::from_ref(one)));
        }
        assert_eq!(new.state.undone_there(&entry_hash(&lost[0])), undone);
    }
}

/// Somebody who changed keys on the lost side alone: by both keys, with the log
/// here that they have joined by the new one, and the side that tells of it.
fn by_two_keys(s: &Scene) -> ([Person; 2], Log, Vec<Signed>) {
    let mut old = Way {
        log: s.at_split.clone(),
        scene: s.clone(),
    };
    assert!(old.changes_keys(3, 90));
    let other = old.scene.people[3].clone();
    let mut new = s.taken_over();
    new.by(&other, proven_join(&new, &other, b"open"));
    let lost = after_fork(&old.log, &s.at_split);
    ([s.people[3].clone(), other], new, lost)
}

/// Of each key, whether it is a member's and whether it is banned.
fn here_and_banned(log: &Log, keys: &[Person; 2]) -> [(bool, bool); 2] {
    let c = &log.state;
    { keys.each_ref() }.map(|who| (c.is_member(&who.id()), c.bans.contains_key(&who.id())))
}

/// Each key somebody is here by is banned by itself: the one that somebody else
/// got hold of leaves the other in, before the side that tells of both is
/// carried and after, and when it is banned again.
#[test]
fn each_key_somebody_is_here_by_is_banned_by_itself() {
    let mut s = scene();
    let owner = &person(1);
    s.at_split.by(owner, proven_invite(b"open"));
    s.at_split.by(owner, community_copies(&["c.example"], &[]));
    let (keys, new, lost) = by_two_keys(&s);
    let mut known = new.clone();
    known.by(owner, carries(&lost));
    assert_eq!(here_and_banned(&known, &keys), [(true, false); 2]);
    let mut later = known.clone();
    taken_over_by(&mut later, owner, "b.example", "c.example", 8);
    for named in 0..2 {
        let mut expected = [(true, false); 2];
        expected[named] = (false, true);
        for (nth, log) in [&new, &known, &later].into_iter().enumerate() {
            let mut log = log.clone();
            log.by(owner, ban(&keys[named]));
            if nth == 0 {
                log.by(owner, carries(&lost));
            }
            assert_eq!(here_and_banned(&log, &keys), expected);
            let back = proven_join(&log, &keys[named], b"open");
            assert!(log.try_by(&keys[named], back).is_err());
            log.by(owner, unban(&keys[named]));
            log.by(owner, ban(&keys[named]));
            assert_eq!(here_and_banned(&log, &keys), expected);
        }
    }
}

/// Whoever banned or removed the old key puts nobody out by the new one who
/// stands above them, also once they are gone; it is told instead.
#[test]
fn who_stands_above_whoever_removed_their_old_key_stays() {
    let mut s = scene();
    let owner = &person(1);
    s.at_split.by(owner, proven_invite(b"open"));
    let mo = s.people[1].clone();
    let (keys, new, tells) = by_two_keys(&s);
    // Banned here.
    for gone in [false, true] {
        let mut log = new.clone();
        log.by(owner, set_roles(&keys[1], &[s.staff()]));
        log.by(&mo, ban(&keys[0]));
        if gone {
            log.by(owner, kick(&mo));
        }
        log.by(owner, carries(&tells));
        let expected = [(false, true), (true, false)];
        assert_eq!(here_and_banned(&log, &keys), expected);
    }
    // Removed on another side, carried before.
    for (nth, change) in [kick(&keys[0]), ban(&keys[0])].into_iter().enumerate() {
        let banned = nth == 1;
        for (above, gone, stays) in [
            (false, false, false),
            (true, false, true),
            (true, true, true),
            (false, true, true),
        ] {
            let removes = s.side(vec![(1, change.clone())]);
            let mut log = new.clone();
            if above {
                log.by(owner, set_roles(&keys[1], &[s.staff()]));
            }
            log.by(owner, carries(&removes));
            if gone {
                log.by(owner, kick(&mo));
            }
            let told = log.state.passed_over(&tells, log.time);
            let expected = if stays { &removes[..] } else { &[] };
            assert_eq!(told, expected, "{nth} {above} {gone}");
            log.by(owner, carries(&tells));
            let new_key = (stays, banned && !stays);
            let expected = [(false, banned), new_key];
            assert_eq!(here_and_banned(&log, &keys), expected);
        }
    }
}

/// Who was unbanned on the lost side and changed keys there stays by the new
/// one, with the role they were given here.
#[test]
fn who_was_unbanned_there_stays_by_their_new_key() {
    let mut s = scene();
    let owner = &person(1);
    s.at_split.by(owner, proven_invite(b"open"));
    let old_key = s.people[3].clone();
    s.at_split.by(owner, ban(&old_key));
    let mut old = Way {
        log: s.at_split.clone(),
        scene: s.clone(),
    };
    old.log.by(owner, unban(&old_key));
    let joins = proven_join(&old.log, &old_key, b"open");
    old.log.by(&old_key, joins);
    assert!(old.changes_keys(3, 90));
    let other = old.scene.people[3].clone();
    let lost = after_fork(&old.log, &s.at_split);
    for parts in [1, lost.len()] {
        let mut new = s.taken_over();
        new.by(&other, proven_join(&new, &other, b"open"));
        new.by(owner, set_roles(&other, &[s.regular]));
        for part in lost.chunks(parts) {
            new.by(owner, carries(part));
        }
        let member = new.state.members.get(&other.id()).expect("stays");
        assert!(member.roles.contains(&s.regular));
        assert!(!new.state.bans.contains_key(&other.id()));
    }
}

/// What was given again after another entry had taken it too is new.
#[test]
fn what_is_given_since_a_side_took_it_is_not_still_taken() {
    let mut s = scene();
    let owner = &person(1);
    let mo = s.people[1].clone();
    let had = s.at_split.state.roles[&s.regular].permissions;
    let none = permits(s.regular, Permissions::NONE);
    let lost = s.side(vec![
        (1, none.clone()),
        (0, permits(s.regular, had)),
        (0, none),
    ]);
    s.at_split = s.taken_over();
    let new = &mut s.at_split;
    new.by(owner, set_roles(&mo, &[]));
    new.by(owner, carries(&lost[..1]));
    let entry = open_entry(&lost[0]).unwrap().0.change.unwrap();
    let hash = entry_hash(&lost[0]);
    assert!(new.state.still_takes(&hash, &entry).is_some());
    new.by(owner, carries(&lost[1..]));
    new.by(owner, permits(s.regular, had));
    assert_eq!(new.state.still_takes(&hash, &entry), None);
}

/// Nobody makes this forget how far others' sides were carried.
#[test]
fn many_sides_by_one_member_push_out_their_own() {
    let s = scene();
    let (carol, eve) = (&s.people[3], &s.people[6]);
    let real = s.side(vec![(1, kick(&s.people[4])), (1, kick(&s.people[5]))]);
    let mut new = s.taken_over();
    new.by(carol, carries(&real[..1]));
    for n in 0..12 {
        let mut old = s.at_split.clone();
        old.time += n;
        let nothing = PbChange::UpdateIdentity(pb::UpdateIdentity {
            document: Some(eve.document_by(&eve.key, 2)),
        });
        old.by(eve, nothing);
        new.by(eve, carries(&after_fork(&old, &s.at_split)));
    }
    assert_eq!(new.state.left_to_carry(&real), &real[1..]);
    new.by(carol, carries(&real[1..]));
}

/// One press takes what the entry would have, and nothing given since.
#[test]
fn what_an_entry_passed_over_would_take_is_known() {
    let s = scene();
    let (owner, carol) = (&s.people[0], &s.people[3]);
    let send = Permissions::SEND_MESSAGES;
    let own = |allow, deny| {
        let target = pb::set_overwrite::Target::Channel(s.channel);
        overwrite(target, Subject::Role(s.regular), allow, deny)
    };
    let lost = s.side(vec![
        (1, permits(s.regular, Permissions::NONE)),
        (1, set_roles(carol, &[])),
        (0, own(Permissions::NONE, send)),
    ]);
    let mut new = s.taken_over();
    new.by(owner, set_roles(&s.people[1], &[]));
    let more = new.by(owner, role("More", Permissions::NONE)).sequence;
    let passed = new.state.passed_over(&lost, new.time);
    assert_eq!(passed, lost[..2]);
    new.by(owner, carries(&lost));
    let takes = |c: &Community, nth: usize| {
        let change = open_entry(&lost[nth]).unwrap().0.change.unwrap();
        c.still_takes(&entry_hash(&lost[nth]), &change)
    };
    assert_eq!(
        takes(&new.state, 0),
        Some(permits(s.regular, Permissions::NONE))
    );
    assert_eq!(takes(&new.state, 1), Some(set_roles(carol, &[])));
    assert_eq!(takes(&new.state, 2), None);
    // Given since.
    new.by(
        owner,
        permits(s.regular, Permissions::ATTACH_FILES.union(send)),
    );
    new.by(owner, set_roles(carol, &[s.regular, more]));
    assert_eq!(takes(&new.state, 0), Some(permits(s.regular, send)));
    assert_eq!(takes(&new.state, 1), Some(set_roles(carol, &[more])));
    // Taken and given again since.
    new.by(owner, permits(s.regular, Permissions::NONE));
    new.by(owner, permits(s.regular, Permissions::ATTACH_FILES));
    new.by(owner, set_roles(carol, &[]));
    new.by(owner, set_roles(carol, &[s.regular]));
    assert_eq!(takes(&new.state, 0), None);
    assert_eq!(takes(&new.state, 1), None);
}

/// Logs with no takeover come to what 0.17.2 made of them, refusals and all:
/// the digest was taken there.
#[test]
fn a_log_without_a_takeover_replays_as_it_did() {
    let s = Scene {
        checked: false,
        ..scene()
    };
    let mut all = Sha256::new();
    for seed in 0..100 {
        let mut draws = Draws(seed);
        let mut log = s.at_split.clone();
        for _ in 0..60 {
            let by = draws.any(7);
            s.step(&mut log, &mut draws, by);
            all.update(access(&log.state));
            all.update(log.state.head_hash);
        }
        let mut again = Community::found(&log.entries[0]).unwrap().0;
        for signed in &log.entries[1..] {
            again.apply(signed).unwrap();
        }
        assert_eq!(access(&again), access(&log.state));
        for who in &s.people {
            let may = log
                .state
                .channel_permissions(&who.id(), s.channel, log.time);
            all.update(may.0.to_be_bytes());
        }
    }
    let digest: String = all.finalize().iter().map(|b| format!("{b:02x}")).collect();
    let then = "fff869104d50ace9c013c3bc08cf1ff3ec2b372ff799bbe2a434c47ccedccb67";
    assert_eq!(digest, then);
}

/// Where the deny is that makes a role be kept.
#[derive(Clone, Copy)]
enum Denied {
    Channel,
    Category,
}

/// A lost side takes the regulars' role from a member while it denies
/// something at `denied`, and is carried, so the member keeps it. With the
/// category, which the channel is in but takes nothing from.
fn role_kept(denied: Denied) -> (Scene, Log, Id) {
    let mut s = scene();
    let owner = &s.people[0].clone();
    let place = s.at_split.by(owner, category("Quiet")).sequence;
    let move_in = PbChange::EditChannel(pb::EditChannel {
        channel: s.channel,
        category: Some(place),
        synced_with_category: Some(false),
        ..Default::default()
    });
    s.at_split.by(owner, move_in);
    let target = match denied {
        Denied::Channel => pb::set_overwrite::Target::Channel(s.channel),
        Denied::Category => pb::set_overwrite::Target::Category(place),
    };
    let subject = Subject::Role(s.regular);
    let deny = overwrite(
        target,
        subject,
        Permissions::NONE,
        Permissions::SEND_MESSAGES,
    );
    s.at_split.by(owner, deny);
    let dave = s.people[4].clone();
    let lost = s.side(vec![(0, set_roles(&dave, &[]))]);
    let mut new = s.taken_over();
    new.by(owner, carries(&lost));
    assert!(new.state.members[&dave.id()].roles.contains(&s.regular));
    (s, new, place)
}

fn delete_category(category: Id) -> PbChange {
    PbChange::DeleteCategory(pb::DeleteCategory { category })
}

#[test]
fn a_role_kept_for_what_it_denies_is_taken_once_it_denies_nothing() {
    for case in ["overwrite", "channel", "category"] {
        let denied = match case {
            "category" => Denied::Category,
            _ => Denied::Channel,
        };
        let (s, mut new, place) = role_kept(denied);
        let owner = &s.people[0];
        let change = match case {
            "overwrite" => s.overwrites(Permissions::NONE),
            "channel" => PbChange::DeleteChannel(pb::DeleteChannel { channel: s.channel }),
            _ => delete_category(place),
        };
        let applied = new.by(owner, change);
        let dave = &new.state.members[&s.people[4].id()];
        assert!(dave.roles.is_empty(), "{case}");
        assert_eq!(new.state.rights, applied.sequence, "{case}");
        assert_eq!(applied.effect, Effect::AccessChanged, "{case}");
    }
}

/// A synced channel's own deny counts again once it no longer follows its
/// category, and a category's deny goes on in the channels that took it once the category is
/// gone.
#[test]
fn a_role_stays_while_anything_still_denies_it() {
    let (s, mut new, place) = role_kept(Denied::Category);
    let owner = &s.people[0];
    let dave = s.people[4].id();
    // The channel's own deny stays as it follows a category without one.
    let (own, mut channels, _) = role_kept(Denied::Channel);
    let follows = PbChange::EditChannel(pb::EditChannel {
        channel: own.channel,
        synced_with_category: Some(true),
        ..Default::default()
    });
    channels.by(&own.people[0], follows);
    assert!(channels.state.members[&dave].roles.contains(&own.regular));
    let synced = PbChange::EditChannel(pb::EditChannel {
        channel: s.channel,
        synced_with_category: Some(true),
        ..Default::default()
    });
    new.by(owner, synced);
    new.by(owner, delete_category(place));
    assert!(new.state.members[&dave].roles.contains(&s.regular));
    let other = new.by(owner, channel("other", 0)).sequence;
    let target = pb::set_overwrite::Target::Channel(other);
    let deny = Permissions::SEND_MESSAGES;
    let subject = Subject::Role(s.regular);
    new.by(owner, overwrite(target, subject, Permissions::NONE, deny));
    new.by(owner, s.overwrites(Permissions::NONE));
    assert!(new.state.members[&dave].roles.contains(&s.regular));
    new.by(
        owner,
        overwrite(target, subject, Permissions::NONE, Permissions::NONE),
    );
    assert!(new.state.members[&dave].roles.is_empty());
}

#[test]
fn a_later_part_gives_back_a_role_taken_after_it_was_kept() {
    let mut s = scene();
    let owner = &s.people[0].clone();
    let dave = s.people[4].clone();
    s.at_split
        .by(owner, s.overwrites(Permissions::SEND_MESSAGES));
    let lost = s.side(vec![
        (0, set_roles(&dave, &[])),
        (0, set_roles(&dave, &[s.regular])),
    ]);
    let mut new = s.taken_over();
    new.by(owner, carries(&lost[..1]));
    new.by(owner, s.overwrites(Permissions::NONE));
    assert!(new.state.members[&dave.id()].roles.is_empty());
    new.by(owner, carries(&lost[1..]));
    assert!(new.state.members[&dave.id()].roles.contains(&s.regular));
}

/// The role may have opened channels that the entry which takes it doesn't
/// name.
#[test]
fn a_tracker_follows_a_role_taken_once_it_denies_nothing() {
    let mut s = scene();
    let owner = &s.people[0].clone();
    let dave = s.people[4].clone();
    let closed = s.at_split.by(owner, channel("regulars", 0)).sequence;
    let target = pb::set_overwrite::Target::Channel(closed);
    let (none, view) = (Permissions::NONE, Permissions::VIEW_CHANNEL);
    let everyone = Subject::Role(EVERYONE);
    s.at_split
        .by(owner, overwrite(target, everyone, none, view));
    let regulars = Subject::Role(s.regular);
    s.at_split
        .by(owner, overwrite(target, regulars, view, none));
    s.at_split
        .by(owner, s.overwrites(Permissions::SEND_MESSAGES));
    let lost = s.side(vec![(0, set_roles(&dave, &[]))]);
    let mut new = s.taken_over();
    new.by(owner, carries(&lost));
    new.by(owner, s.overwrites(Permissions::NONE));
    let (mut state, founded) = Community::found(&new.entries[0]).unwrap();
    let mut tracker = crate::encryption::ReaderTracker::default();
    tracker.observe(&state, &founded.effect, &|_| None);
    for entry in &new.entries[1..] {
        let applied = state.apply(entry).unwrap();
        tracker.observe(&state, &applied.effect, &|_| None);
    }
    let mut fresh = crate::encryption::ReaderTracker::default();
    fresh.observe(&state, &Effect::AccessChanged, &|_| None);
    assert!(
        !state
            .channel_permissions(&dave.id(), closed, 0)
            .contains(view)
    );
    assert_eq!(tracker.readers, fresh.readers);
}

#[test]
fn a_kept_role_is_taken_after_planned_moves_and_failovers_too() {
    let (s, mut new, _) = role_kept(Denied::Channel);
    let owner = &s.people[0];
    let dave = s.people[4].id();
    new.by(owner, community_copies(&["d.example"], &[]));
    let plan = PbChange::HubMove(pb::HubMove {
        space: 9,
        to_domain: "d.example".into(),
        reason: pb::MoveReason::Manual as i32,
        base_sequence: new.state.head_sequence,
        reachability: vec![],
    });
    new.by(owner, plan);
    assert!(new.state.left_to_carry(&new.entries).is_empty());
    assert!(new.state.given_before(&new.entries).is_empty());
    let mut moved = new.clone();
    moved.by(owner, s.overwrites(Permissions::NONE));
    assert!(moved.state.members[&dave].roles.is_empty());
    // A failover after the move, whose lost side is carried as any.
    new.by(owner, community_copies(&["e.example"], &[]));
    let mut old = new.clone();
    old.by(owner, kick(&s.people[5]));
    let lost = after_fork(&old, &new);
    taken_over_by(&mut new, owner, "d.example", "e.example", 10);
    new.by(owner, carries(&lost));
    assert!(!new.state.is_member(&s.people[5].id()));
    assert!(new.state.members[&dave].roles.contains(&s.regular));
    new.by(owner, s.overwrites(Permissions::NONE));
    assert!(new.state.members[&dave].roles.is_empty());
}

/// Follows `change` by `by` in the log and in `shadow`.
fn shadowed(log: &mut Log, shadow: &mut Shadow, by: &Person, change: PbChange) {
    let before = log.state.clone();
    let signed = log.next(&by.key, change);
    let effect = log.state.apply(&signed).unwrap().effect;
    log.entries.push(signed.clone());
    let (entry, _) = open_entry(&signed).unwrap();
    shadow.follow(Some(&before), &log.state, &entry, &effect);
}

/// Who `shadow` says sees the channel that they were let into against the
/// rules.
fn called_let_in(s: &Scene, log: &Log, shadow: &Shadow) -> Vec<PublicKey> {
    let mut all = shadow.let_in(&log.state, &BTreeMap::new());
    let let_in = all.remove(&s.channel).unwrap_or_default();
    let_in.people.into_iter().collect()
}

#[test]
fn a_shadow_takes_a_kept_role_as_the_log_does() {
    let (s, mut new, _) = role_kept(Denied::Channel);
    let owner = &s.people[0];
    let mut shadow = Shadow::of(&new.state);
    shadowed(
        &mut new,
        &mut shadow,
        owner,
        s.overwrites(Permissions::NONE),
    );
    assert!(new.state.members[&s.people[4].id()].roles.is_empty());
    let deny = s.overwrites(Permissions::VIEW_CHANNEL);
    shadowed(&mut new, &mut shadow, owner, deny);
    assert_eq!(called_let_in(&s, &new, &shadow), []);
}

/// Where the deny went against the rules, a server that keeps them has it
/// still, and the role with it.
#[test]
fn a_shadow_keeps_a_role_whose_deny_went_against_the_rules() {
    let mut s = scene();
    let owner = &s.people[0].clone();
    let (moderator, dave) = (s.people[1].clone(), s.people[4].clone());
    let closed = s.overwrites(Permissions::VIEW_CHANNEL);
    s.at_split.by(owner, closed);
    let lost = s.side(vec![(0, set_roles(&dave, &[]))]);
    let mut new = s.taken_over();
    new.by(owner, carries(&lost));
    new.by(owner, timeout(&moderator, FAR));
    let mut shadow = Shadow::of(&new.state);
    let opens = s.overwrites(Permissions::NONE);
    shadowed(&mut new, &mut shadow, &moderator, opens);
    assert!(new.state.members[&dave.id()].roles.is_empty());
    assert!(called_let_in(&s, &new, &shadow).contains(&dave.id()));
}
