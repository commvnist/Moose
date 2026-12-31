//! [`Shadow`] against a plain second way to say the same, with random
//! changes.

use super::*;
use pb::set_overwrite::Target;

const NONE: Permissions = Permissions::NONE;

/// As an app follows a log.
#[derive(Default)]
struct Follows(Option<Shadow>);

impl Follows {
    /// Applies `signed`; whether it broke the rules on who sees what.
    fn apply(&mut self, state: &mut Community, signed: &Signed) -> Result<bool, EntryError> {
        let (entry, _) = open_entry(signed)?;
        let breaks = state.breaks_sight(signed);
        let change = entry.change.as_ref().unwrap();
        let wanted = match self.0 {
            None => breaks,
            Some(ref shadow) => breaks || shadow.needs_before(change),
        };
        let before = wanted.then(|| state.clone());
        let effect = state.apply(signed)?.effect;
        if self.0.is_none() {
            self.0 = before.as_ref().map(Shadow::of);
        }
        if let Some(shadow) = &mut self.0 {
            shadow.follow(before.as_ref(), state, &entry, &effect);
            if shadow.is_even() {
                self.0 = None;
            }
        }
        Ok(breaks)
    }

    fn open(&self, state: &Community) -> BTreeMap<Id, LetIn> {
        let shadow = self.0.as_ref();
        shadow.map_or_else(BTreeMap::new, |s| s.let_in(state, &BTreeMap::new()))
    }
}

type Set = BTreeMap<Subject, i8>;

/// What decides who sees what: -1 keeps out, 1 lets see.
#[derive(Clone, Debug, Default, PartialEq)]
struct Plain {
    owner: Option<PublicKey>,
    /// Whether each role lets see every place, and whatever is set.
    roles: BTreeMap<Id, (bool, bool)>,
    people: BTreeMap<PublicKey, BTreeSet<Id>>,
    gone: BTreeSet<PublicKey>,
    bots: BTreeMap<PublicKey, BTreeSet<Id>>,
    categories: BTreeMap<Id, Set>,
    channels: BTreeMap<Id, (Option<Id>, bool, Set)>,
    /// Who sees a channel as only someone not entitled let them, though this
    /// shows it to them.
    held: BTreeSet<(Id, Subject)>,
}

impl Plain {
    fn set(&self, channel: Id) -> &Set {
        match &self.channels[&channel] {
            (Some(category), true, _) => &self.categories[category],
            (.., own) => own,
        }
    }

    /// Whether someone with `roles` and this set for them alone sees it.
    fn seen(&self, alone: i8, roles: &BTreeSet<Id>, set: &Set) -> bool {
        let with = || {
            let all = roles.iter().chain([&EVERYONE]);
            all.filter_map(|r| self.roles.get(r))
        };
        if with().any(|r| r.1) {
            return true;
        }
        let of = |role: &Id| set.get(&Subject::Role(*role)).copied().unwrap_or(0);
        let held: Vec<i8> = roles.iter().map(of).collect();
        let by_role = match held.contains(&1) {
            true => 1,
            false => held.into_iter().min().unwrap_or(0),
        };
        let levels = [alone, by_role, of(&EVERYONE)];
        match levels.into_iter().find(|l| *l != 0) {
            Some(level) => level > 0,
            None => with().any(|r| r.0),
        }
    }

    fn sees(&self, who: &PublicKey, set: &Set) -> bool {
        let none = BTreeSet::new();
        let alone = set.get(&Subject::Member(*who)).copied().unwrap_or(0);
        self.owner == Some(*who) || self.seen(alone, self.people.get(who).unwrap_or(&none), set)
    }

    fn role_sees(&self, role: Id, set: &Set) -> bool {
        self.seen(0, &[role].into(), set)
    }

    /// Whether `next` lets anyone in where `by` sees nothing.
    fn opens(&self, by: &PublicKey, next: &Self) -> bool {
        let categories = self.categories.iter();
        let categories = categories.filter_map(|(id, set)| Some((set, next.categories.get(id)?)));
        let channels = self.channels.keys();
        let channels = channels.filter(|id| next.channels.contains_key(id));
        let channels = channels.map(|id| (self.set(*id), next.set(*id)));
        channels.chain(categories).any(|(was, is)| {
            let mut people = self.people.keys().chain(&self.gone);
            let mut roles = next.roles.keys();
            !self.sees(by, was)
                && (people.any(|m| next.sees(m, is) && !self.sees(m, was))
                    || roles.any(|&r| next.role_sees(r, is) && !self.role_sees(r, was)))
        })
    }

    fn put(set: &mut Set, who: Subject, level: i8) {
        set.remove(&who);
        if level != 0 {
            set.insert(who, level);
        }
    }

    /// One thing `by` changes, unless that breaks the rules.
    fn part(&mut self, by: &PublicKey, write: impl FnOnce(&mut Self)) {
        let mut next = self.clone();
        write(&mut next);
        if self.owner == Some(*by) || !self.opens(by, &next) {
            *self = next;
        }
    }

    /// This after an entry by `by` that made of the log's state `was` what
    /// is `is`. Mo may only say who sees a channel they move while everyone
    /// is an administrator, and never what Mallory does.
    fn follow(
        &mut self,
        by: &PublicKey,
        [mallory, mo]: [&PublicKey; 2],
        was: &Self,
        is: &Self,
        change: &PbChange,
    ) {
        let first = self.clone();
        let mut refused = None;
        for who in is.people.keys() {
            if !was.people.contains_key(who) {
                self.people.insert(*who, BTreeSet::new());
            }
        }
        self.people.retain(|who, _| is.people.contains_key(who));
        self.gone.clone_from(&is.gone);
        for who in is.bots.keys() {
            if !was.bots.contains_key(who) {
                self.bots.insert(*who, BTreeSet::new());
            }
        }
        self.bots.retain(|who, _| is.bots.contains_key(who));
        for (id, role) in &is.roles {
            if !was.roles.contains_key(id) {
                self.roles.insert(*id, *role);
            }
        }
        for id in is.categories.keys() {
            if !was.categories.contains_key(id) {
                self.categories.insert(*id, Set::new());
            }
        }
        for (id, new) in &is.channels {
            if !was.channels.contains_key(id) {
                self.channels.insert(*id, new.clone());
            }
        }
        self.channels.retain(|id, _| is.channels.contains_key(id));
        self.bots.values_mut().for_each(|sees| {
            sees.retain(|id| is.channels.contains_key(id));
        });
        match change {
            PbChange::SetOverwrite(c) => {
                let (to, subject) = (c.target.unwrap(), subject_of(c));
                let level = |o: &Self| {
                    let set = match to {
                        Target::Channel(id) => o.set(id),
                        Target::Category(id) => &o.categories[&id],
                    };
                    set.get(&subject).copied().unwrap_or(0)
                };
                let (old, new) = (level(was), level(is));
                self.part(by, |s| match to {
                    Target::Channel(id) => {
                        let mut set = s.set(id).clone();
                        if old != new {
                            Self::put(&mut set, subject, new);
                        }
                        let channel = s.channels.get_mut(&id).unwrap();
                        (channel.1, channel.2) = (false, set);
                    }
                    Target::Category(id) => {
                        if old != new {
                            Self::put(s.categories.get_mut(&id).unwrap(), subject, new);
                        }
                    }
                });
            }
            PbChange::EditChannel(c) => {
                let (old, new) = (&was.channels[&c.channel], &is.channels[&c.channel]);
                let mut next = self.clone();
                let channel = next.channels.get_mut(&c.channel).unwrap();
                if old.0 != new.0 {
                    channel.0 = new.0;
                }
                if old.1 != new.1 {
                    channel.1 = new.1;
                }
                channel.1 &= channel.0.is_some();
                let (from, to) = (self.set(c.channel), next.set(c.channel));
                let same = from == to;
                let above = Subject::Member(*mallory);
                let sets =
                    by != mo || self.roles[&EVERYONE].1 && from.get(&above) == to.get(&above);
                let may = sets && !self.opens(by, &next);
                if self.owner == Some(*by) || same || may {
                    *self = next;
                } else {
                    refused = Some(c.channel);
                }
            }
            PbChange::SetMemberRoles(c) => {
                let who = key(&c.member).unwrap();
                let (old, new) = (&was.people[&who], &is.people[&who]);
                let mut next = self.clone();
                let held = next.people.get_mut(&who).unwrap();
                held.extend(new.difference(old));
                held.retain(|role| new.contains(role) || !old.contains(role));
                if self.owner == Some(*by) || !self.opens(by, &next) {
                    *self = next;
                } else {
                    for role in new.difference(old) {
                        self.part(by, |s| {
                            s.people.get_mut(&who).unwrap().insert(*role);
                        });
                    }
                    for role in old.difference(new) {
                        self.part(by, |s| {
                            s.people.get_mut(&who).unwrap().remove(role);
                        });
                    }
                }
            }
            PbChange::EditRole(c) => {
                let (old, new) = (was.roles[&c.role], is.roles[&c.role]);
                self.part(by, |s| {
                    let role = s.roles.get_mut(&c.role).unwrap();
                    role.0 = (role.0 || new.0 && !old.0) && (new.0 || !old.0);
                    role.1 = (role.1 || new.1 && !old.1) && (new.1 || !old.1);
                });
                let role = self.roles.get_mut(&c.role).unwrap();
                role.0 &= new.0 || !old.0;
                role.1 &= new.1 || !old.1;
            }
            PbChange::DeleteRole(c) => self.part(by, |s| s.drop_role(c.role)),
            PbChange::DeleteCategory(c) => self.drop_category(c.category),
            PbChange::AddBot(_) | PbChange::EditBot(_) => {
                for (bot, new) in &is.bots {
                    let old = was.bots.get(bot).cloned().unwrap_or_default();
                    for id in new.difference(&old) {
                        if self.sees(by, self.set(*id)) {
                            self.bots.get_mut(bot).unwrap().insert(*id);
                        }
                    }
                    for id in old.difference(new) {
                        self.bots.get_mut(bot).unwrap().remove(id);
                    }
                }
            }
            _ => {}
        }
        let gone = self.roles.keys().filter(|r| !is.roles.contains_key(r));
        for id in gone.copied().collect::<Vec<Id>>() {
            self.roles.insert(id, (false, false));
            let sets = self.channels.values_mut().map(|c| &mut c.2);
            let mut denies = false;
            for set in sets.chain(self.categories.values_mut()) {
                let role = Subject::Role(id);
                if set.get(&role) == Some(&1) {
                    set.remove(&role);
                }
                denies |= set.contains_key(&role);
            }
            if !denies || !self.people.values().any(|held| held.contains(&id)) {
                self.drop_role(id);
            }
        }
        let entitled = |id: Id| {
            let saw = |s: &Self| s.sees(by, s.set(id));
            self.owner == Some(*by) || refused != Some(id) && saw(was) && saw(&first)
        };
        let mut held = std::mem::take(&mut self.held);
        if moves_sight(change) {
            for id in is.channels.keys().filter(|id| !entitled(**id)) {
                held.extend(is.newly(was, *id).into_iter().filter_map(|who| {
                    let shown = self.shows(&who, self.set(*id));
                    shown.then_some((*id, who))
                }));
            }
        }
        held.retain(|(id, who)| {
            is.channels.contains_key(id)
                && is.is_here(who)
                && is.shows(who, is.set(*id))
                && !(entitled(*id) && is.lets(was, change, *id, who))
        });
        self.held = held;
    }

    fn is_here(&self, who: &Subject) -> bool {
        match who {
            Subject::Member(who) => self.people.contains_key(who),
            Subject::Role(role) => self.roles.contains_key(role),
        }
    }

    fn shows(&self, who: &Subject, set: &Set) -> bool {
        match who {
            Subject::Member(who) => self.sees(who, set),
            Subject::Role(role) => self.role_sees(*role, set),
        }
    }

    /// Who sees `channel` here and didn't in `was`.
    fn newly(&self, was: &Self, channel: Id) -> Vec<Subject> {
        if !was.channels.contains_key(&channel) {
            return Vec::new();
        }
        let people = self.people.keys().map(|who| Subject::Member(*who));
        let all = people.chain(self.roles.keys().map(|role| Subject::Role(*role)));
        let owner = self.owner.map(Subject::Member);
        all.filter(|who| Some(*who) != owner)
            .filter(|who| self.shows(who, self.set(channel)) && !was.shows(who, was.set(channel)))
            .collect()
    }

    /// Whether `change`, which made this of `was`, says itself that `who`
    /// sees `channel`.
    fn lets(&self, was: &Self, change: &PbChange, channel: Id, who: &Subject) -> bool {
        match change {
            PbChange::SetOverwrite(c) if Permissions(c.allow).contains(VIEW) => {
                let there = match c.target.unwrap() {
                    Target::Channel(id) => id == channel,
                    Target::Category(id) => {
                        let (category, synced, _) = &self.channels[&channel];
                        *synced && *category == Some(id)
                    }
                };
                let named = match (subject_of(c), who) {
                    (Subject::Role(EVERYONE), _) => true,
                    (Subject::Role(role), Subject::Member(who)) => self.people[who].contains(&role),
                    (subject, who) => subject == *who,
                };
                there && named
            }
            PbChange::SetMemberRoles(c) => {
                let given = |who: &PublicKey| {
                    let mut new = self.people[who].difference(&was.people[who]);
                    new.any(|role| {
                        let (view, all) = self.roles[role];
                        let set = self.set(channel).get(&Subject::Role(*role)).copied();
                        match set {
                            Some(level) if level > 0 => true,
                            Some(_) => false,
                            None => view || all,
                        }
                    })
                };
                matches!(who, Subject::Member(who) if key(&c.member) == Ok(*who) && given(who))
            }
            _ => false,
        }
    }

    fn drop_role(&mut self, id: Id) {
        self.roles.remove(&id);
        for held in self.people.values_mut() {
            held.remove(&id);
        }
        let sets = self.channels.values_mut().map(|c| &mut c.2);
        for set in sets.chain(self.categories.values_mut()) {
            set.remove(&Subject::Role(id));
        }
    }

    fn drop_category(&mut self, id: Id) {
        let set = self.categories.remove(&id).unwrap();
        for channel in self.channels.values_mut().filter(|c| c.0 == Some(id)) {
            if channel.1 {
                channel.2.clone_from(&set);
            }
            (channel.0, channel.1) = (None, false);
        }
    }

    /// The log's state, said so; `everyone` who was ever here.
    fn of(state: &Community, everyone: &[PublicKey]) -> Self {
        let set = |set: &BTreeMap<Subject, Overwrite>| -> Set {
            let all = set.iter().map(|(who, o)| {
                let (allows, denies) = (o.allow.contains(VIEW), o.deny.contains(VIEW));
                (*who, i8::from(allows) - i8::from(denies))
            });
            all.filter(|(_, level)| *level != 0).collect()
        };
        let may = |r: &Role| {
            let admin = r.permissions.contains(Permissions::ADMINISTRATOR);
            (r.permissions.contains(VIEW), admin)
        };
        let mut plain = Self {
            owner: Some(state.owner),
            ..Default::default()
        };
        for (who, m) in &state.members {
            if let Some(bot) = &m.bot {
                let sees = bot.grants.iter().filter(|(_, p)| p.contains(VIEW));
                plain.bots.insert(*who, sees.map(|(id, _)| *id).collect());
            } else {
                plain.people.insert(*who, m.roles.clone());
            }
        }
        for who in everyone {
            if !state.members.contains_key(who) {
                plain.gone.insert(*who);
            }
        }
        for (id, role) in &state.roles {
            plain.roles.insert(*id, may(role));
        }
        for (id, c) in &state.categories {
            plain.categories.insert(*id, set(&c.overwrites));
        }
        for (id, c) in &state.channels {
            let channel = (c.category, c.synced, set(&c.overwrites));
            plain.channels.insert(*id, channel);
        }
        plain
    }

    /// Who sees each channel of `real` and doesn't here.
    fn let_in(&self, real: &Self) -> BTreeMap<Id, LetIn> {
        let mut open = BTreeMap::new();
        for &id in real.channels.keys() {
            let (is, should) = (real.set(id), self.set(id));
            let mut let_in = LetIn::default();
            for who in real.people.keys() {
                if real.sees(who, is) && !self.sees(who, should) {
                    let_in.people.insert(*who);
                }
            }
            for (bot, sees) in &real.bots {
                if sees.contains(&id) && !self.bots[bot].contains(&id) {
                    let_in.people.insert(*bot);
                }
            }
            for &role in real.roles.keys() {
                if real.role_sees(role, is) && !self.role_sees(role, should) {
                    let_in.roles.insert(role);
                }
            }
            for (_, who) in self.held.iter().filter(|(held, _)| *held == id) {
                match who {
                    Subject::Member(who) => let_in.people.insert(*who),
                    Subject::Role(role) => let_in.roles.insert(*role),
                };
            }
            if !let_in.is_empty() {
                open.insert(id, let_in);
            }
        }
        open
    }
}

fn subject_of(c: &pb::SetOverwrite) -> Subject {
    match c.subject.as_ref().unwrap() {
        pb::set_overwrite::Subject::Role(role) => Subject::Role(*role),
        pb::set_overwrite::Subject::Member(who) => Subject::Member(key(who).unwrap()),
    }
}

/// The owner, Mallory, who manages all but isn't an administrator, and Mo,
/// who may only move channels, change whatever they may at random; where
/// `honest`, only what a server that keeps the rules takes. Counts the
/// states, those with someone let in, and the entries that broke the rules.
fn wander(honest: bool, seed: u64, steps: usize) -> [usize; 3] {
    let mut state = seed.wrapping_mul(0x9e37_79b9_7f4a_7c15);
    let mut below = move |n: usize| {
        state ^= state << 13;
        state ^= state >> 7;
        state ^= state << 17;
        ((state >> 11) % n as u64) as usize
    };
    let people: Vec<Person> = (0..7).map(|_| Person::new()).collect();
    let [owner, mallory, mo] = [&people[0], &people[1], &people[2]];
    let others = &people[3..];
    let bot = BotKeys::new();
    let ids: Vec<PublicKey> = people.iter().map(Person::id).collect();
    let mut log = Log::found(owner);
    for person in &people[1..] {
        log.admit(owner, person);
    }
    let channels = Permissions::MANAGE_CHANNELS;
    let all = channels | Permissions::MANAGE_ROLES | Permissions::MANAGE_SERVER | VIEW;
    let top = log.by(owner, role("Top", all)).sequence;
    log.by(owner, set_roles(mallory, &[top]));
    let moves = log.by(owner, role("Movers", channels)).sequence;
    log.by(owner, set_roles(mo, &[moves]));
    for _ in 0..3 {
        log.by(owner, role("r", NONE));
    }
    for _ in 0..2 {
        let within = log.by(owner, category("c")).sequence;
        log.by(owner, channel("ch", within));
        log.by(owner, channel("ch", 0));
    }
    let mut follows = Follows::default();
    let mut plain = Plain::of(&log.state, &ids);
    let mut counts = [0; 3];
    for _ in 0..steps {
        let c = &log.state;
        let pick = |ids: &[Id], n: usize| ids.get(n % ids.len().max(1)).copied().unwrap_or(0);
        let lower = c.roles.keys().copied();
        let lower: Vec<Id> = lower
            .filter(|r| ![EVERYONE, top, moves].contains(r))
            .collect();
        let places: Vec<Id> = c.channels.keys().copied().collect();
        let a_channel = pick(&places, below(99));
        let places: Vec<Id> = c.categories.keys().copied().collect();
        let a_category = pick(&places, below(99));
        let a_role = pick(&lower, below(99));
        let mut by = [owner, mallory][below(2)];
        let to = match below(3) {
            0 => Target::Category(a_category),
            _ => Target::Channel(a_channel),
        };
        let change = match below(24) {
            0..9 => {
                let who = match below(5) {
                    0 => Subject::Role(EVERYONE),
                    1 | 2 => Subject::Role(a_role),
                    _ => Subject::Member(people[1 + below(6)].id()),
                };
                let (allow, deny) = [(VIEW, NONE), (NONE, VIEW), (NONE, NONE)][below(3)];
                overwrite(to, who, allow, deny)
            }
            9..13 => {
                let who = [mallory, &others[0], &others[1], &others[2], &others[3]][below(5)];
                let mut held = lower.clone();
                held.retain(|_| below(3) == 0);
                if who.id() == mallory.id() {
                    held.push(top);
                }
                set_roles(who, &held)
            }
            13..15 => {
                let may = [NONE, VIEW, VIEW, NONE, Permissions::ADMINISTRATOR][below(5)];
                PbChange::EditRole(pb::EditRole {
                    role: [EVERYONE, a_role][below(2)],
                    permissions: Some(may.0),
                    ..Default::default()
                })
            }
            15..18 => {
                if below(3) == 0 {
                    by = mo;
                }
                let category = [None, Some(0), Some(a_category), Some(a_category)];
                let synced = [None, Some(false), Some(true), Some(true)];
                PbChange::EditChannel(pb::EditChannel {
                    channel: a_channel,
                    category: category[below(4)],
                    synced_with_category: synced[below(4)],
                    ..Default::default()
                })
            }
            18 if below(3) == 0 => PbChange::DeleteRole(pb::DeleteRole { role: a_role }),
            18 => role("r", [NONE, VIEW][below(2)]),
            19 if below(3) == 0 => PbChange::DeleteCategory(pb::DeleteCategory {
                category: a_category,
            }),
            19 => category("c"),
            20 if places.len() > 1 && below(2) == 0 => {
                PbChange::DeleteChannel(pb::DeleteChannel { channel: a_channel })
            }
            20 => channel("ch", [0, a_category][below(2)]),
            21 => {
                let who = &others[below(4)];
                if c.members.contains_key(&who.id()) {
                    PbChange::Kick(pb::Kick {
                        member: who.id().to_vec(),
                        ..Default::default()
                    })
                } else {
                    by = who;
                    join(who, who.id().as_bytes())
                }
            }
            n => {
                let mut grants = Vec::new();
                for id in c.channels.keys() {
                    if below(3) == 0 {
                        grants.push(grant(*id, VIEW));
                    }
                }
                if !c.members.contains_key(&bot.person.id()) {
                    add_bot(&bot, grants)
                } else if n == 22 && below(3) == 0 {
                    remove_bot(&bot)
                } else {
                    PbChange::EditBot(pb::EditBot {
                        bot: bot.person.id().to_vec(),
                        grants,
                        card: None,
                    })
                }
            }
        };
        let signed = log.next(&by.key, change.clone());
        if honest && log.state.check_new(&signed).is_err() {
            continue;
        }
        let was = Plain::of(&log.state, &ids);
        let mut next = log.state.clone();
        let Ok(broke) = follows.apply(&mut next, &signed) else {
            continue;
        };
        log.state = next;
        let is = Plain::of(&log.state, &ids);
        plain.follow(&by.id(), [&mallory.id(), &mo.id()], &was, &is, &change);
        let open = follows.open(&log.state);
        if let Some(shadow) = &follows.0 {
            let shadow = Plain::of(&shadow.state, &ids);
            let mut plain = plain.clone();
            plain.held.clear();
            assert_eq!(shadow, plain, "seed {seed}: {change:?} by {:?}", by.id());
        }
        // Whoever is let in by someone who doesn't see it is told of.
        for &id in is.channels.keys().filter(|_| moves_sight(&change)) {
            if was.channels.contains_key(&id) && !was.sees(&by.id(), was.set(id)) {
                for who in is.newly(&was, id) {
                    let told = open.get(&id).is_some_and(|open| match who {
                        Subject::Member(who) => open.people.contains(&who),
                        Subject::Role(role) => open.roles.contains(&role),
                    });
                    assert!(told, "seed {seed}: {change:?} lets {who:?} into {id}");
                }
            }
        }
        let by = by.id();
        assert_eq!(open, plain.let_in(&is), "seed {seed}: {change:?} by {by:?}");
        if let Some(shadow) = &follows.0 {
            let named = shadow.opened_by(&log.state, &open);
            assert!(named.keys().eq(open.keys()), "seed {seed}");
            assert!(
                !named
                    .values()
                    .any(|o| o.by == owner.id() || o.joined.is_some())
            );
        } else {
            assert_eq!(plain, is, "seed {seed}: {change:?}");
            assert!(plain.held.is_empty());
        }
        counts[0] += 1;
        counts[1] += usize::from(!open.is_empty());
        counts[2] += usize::from(broke);
    }
    counts
}

fn wanders(honest: bool) -> [usize; 3] {
    // In the thirteenth it shows whether whoever is held is ever let go.
    (1..=13).fold([0; 3], |sum, seed| {
        let more = wander(honest, seed, 250);
        [0, 1, 2].map(|n| sum[n] + more[n])
    })
}

#[test]
fn nobody_is_let_in_on_a_server_that_keeps_the_rules() {
    let [states, open, broke] = wanders(true);
    assert_eq!((open, broke), (0, 0));
    assert!(states > 1500, "{states}");
}

#[test]
fn whoever_is_let_in_is_who_would_not_be_without_what_broke_the_rules() {
    let [states, open, broke] = wanders(false);
    assert!(open > 500 && states - open > 200, "{open} of {states}");
    assert!(broke > 100, "{broke}");
}

/// Alice, who left with a new key, is still named, and what was set for her
/// is still hers.
#[test]
fn whoever_let_them_in_is_named_by_the_key_they_have_now() {
    let [owner, alice, dana] = [(); 3].map(|()| Person::new());
    let mut log = Log::found(&owner);
    log.admit(&owner, &alice);
    log.admit(&owner, &dana);
    let keepers = log.by(&owner, role("Keepers", Permissions::MANAGE_ROLES));
    log.by(&owner, set_roles(&alice, &[keepers.sequence]));
    let plans = log.by(&owner, channel("plans", 0)).sequence;
    let to = Target::Channel(plans);
    let everyone = Subject::Role(EVERYONE);
    log.by(&owner, overwrite(to, everyone, NONE, VIEW));

    let mut follows = Follows::default();
    let mut step = |log: &mut Log, by: &SigningKey, change: PbChange| {
        let signed = log.next(by, change);
        follows.apply(&mut log.state, &signed).unwrap();
        let open = follows.open(&log.state);
        let shadow = follows.0.as_ref();
        let by = shadow.map(|s| s.opened_by(&log.state, &open));
        let by = by.unwrap_or_default().into_iter();
        let by = by.map(|(id, opened)| (id, opened.by));
        (open, by.collect::<BTreeMap<_, _>>())
    };
    let let_in = |who: &[PublicKey]| {
        let let_in = LetIn {
            people: who.iter().copied().collect(),
            roles: BTreeSet::new(),
        };
        BTreeMap::from([(plans, let_in)])
    };
    for who in [&alice, &dana] {
        let who = Subject::Member(who.id());
        step(&mut log, &alice.key, overwrite(to, who, VIEW, NONE));
    }
    let key = SigningKey::generate();
    let statement = sign_rotation(&alice.recovery, alice.id(), key.public(), log.time);
    let document = alice.document_by(&key, 1);
    let (open, by) = step(&mut log, &key, rotate(statement, document));
    assert_eq!(open, let_in(&[key.public(), dana.id()]));
    assert_eq!(by, BTreeMap::from([(plans, key.public())]));
    let (open, by) = step(&mut log, &key, PbChange::Leave(pb::Leave {}));
    assert_eq!(open, let_in(&[dana.id()]));
    assert_eq!(by, BTreeMap::from([(plans, key.public())]));
    let who = Subject::Member(dana.id());
    let (open, _) = step(&mut log, &owner.key, overwrite(to, who, NONE, NONE));
    assert!(open.is_empty());
}

/// [`Follows`] after `entries`, and whom it holds in `channel`.
fn after(log: &mut Log, entries: Vec<(&SigningKey, PbChange)>, channel: Id) -> LetIn {
    let mut follows = Follows::default();
    for (by, change) in entries {
        let signed = log.next(by, change);
        follows.apply(&mut log.state, &signed).unwrap();
    }
    let open = follows.open(&log.state);
    let shadow = follows.0.as_ref();
    let named = shadow.map(|s| s.opened_by(&log.state, &open));
    assert!(named.unwrap_or_default().keys().eq(open.keys()));
    open.get(&channel).cloned().unwrap_or_default()
}

/// Alice, who manages roles, and a channel only she and the owner see.
fn plans() -> (Log, [Person; 3], Id) {
    let [owner, alice, dana] = [(); 3].map(|()| Person::new());
    let mut log = Log::found(&owner);
    log.admit(&owner, &alice);
    let may = Permissions::MANAGE_ROLES | Permissions::CREATE_INVITE;
    let keepers = log.by(&owner, role("Keepers", may)).sequence;
    log.by(&owner, set_roles(&alice, &[keepers]));
    let plans = log.by(&owner, channel("plans", 0)).sequence;
    let to = Target::Channel(plans);
    log.by(&owner, overwrite(to, Subject::Role(EVERYONE), NONE, VIEW));
    let who = Subject::Member(alice.id());
    log.by(&owner, overwrite(to, who, VIEW, NONE));
    (log, [owner, alice, dana], plans)
}

#[test]
fn whoever_is_timed_out_lets_nobody_in() {
    let (mut log, [owner, alice, dana], plans) = plans();
    log.admit(&owner, &dana);
    let all = Permissions::MANAGE_ROLES | Permissions::MANAGE_SERVER;
    let manager = log.by(&owner, role("Manager", all)).sequence;
    log.by(&owner, set_roles(&alice, &[manager]));
    let bot = BotKeys::new();
    let with_bot = add_bot(&bot, vec![grant(plans, VIEW)]);
    let let_in = overwrite(
        Target::Channel(plans),
        Subject::Member(dana.id()),
        VIEW,
        NONE,
    );
    let mut as_before = log.clone();
    let both = |let_in: PbChange| vec![(&alice.key, let_in), (&alice.key, with_bot.clone())];
    let open = after(&mut as_before, both(let_in.clone()), plans);
    assert!(open.is_empty());
    let until = log.time + 3_600;
    log.by(
        &owner,
        PbChange::Timeout(pb::Timeout {
            member: alice.id().to_vec(),
            until,
            ..Default::default()
        }),
    );
    let open = after(&mut log.clone(), both(let_in), plans);
    assert_eq!(open.people, [dana.id(), bot.person.id()].into());
    let open = after(&mut log, vec![(&alice.key, with_bot.clone())], plans);
    assert_eq!(open.people, [bot.person.id()].into());
}

/// Whoever comes by it is let in by them, also once their time-out is over;
/// not so by one made before, or once it is revoked.
#[test]
fn an_invite_made_while_timed_out_lets_people_in() {
    let (mut log, [owner, alice, dana], _) = plans();
    let hall = log.by(&owner, channel("hall", 0)).sequence;
    let until = log.time + 3_600;
    log.by(&alice, invite(b"before", 0, 0));
    log.by(
        &owner,
        PbChange::Timeout(pb::Timeout {
            member: alice.id().to_vec(),
            until,
            ..Default::default()
        }),
    );
    let mut follows = Follows::default();
    let signed = log.next(&alice.key, invite(b"during", 0, 0));
    assert!(follows.apply(&mut log.state, &signed).unwrap());
    assert!(follows.open(&log.state).is_empty());
    let joins = |follows: &mut Follows, log: &mut Log, code: &[u8]| {
        let signed = log.next(&dana.key, join(&dana, code));
        follows.apply(&mut log.state, &signed).unwrap();
        let open = follows.open(&log.state);
        let by = follows.0.as_ref().map(|s| s.opened_by(&log.state, &open));
        by.and_then(|by| by.get(&hall).copied())
    };
    let (mut before, mut other) = (log.clone(), follows.0.clone().map(|s| Follows(Some(s))));
    let none = joins(other.as_mut().unwrap(), &mut before, b"before");
    assert_eq!(none, None);
    log.time = until + 60;
    let opened = joins(&mut follows, &mut log, b"during");
    let joined = Some(Joined::ByTimedOut);
    let by = alice.id();
    assert_eq!(opened, Some(OpenedBy { by, joined }));
    // Dana's key changes, and she is still who joined so.
    let key = SigningKey::generate();
    let statement = sign_rotation(&dana.recovery, dana.id(), key.public(), log.time);
    let signed = log.next(&key, rotate(statement, dana.document_by(&key, 1)));
    follows.apply(&mut log.state, &signed).unwrap();
    let open = follows.open(&log.state);
    let named = follows.0.as_ref().unwrap().opened_by(&log.state, &open);
    assert_eq!(named[&hall], OpenedBy { by, joined });
    // Nothing is left of it once both are gone.
    let revoked = PbChange::RevokeInvite(pb::RevokeInvite {
        code_hash: invite_code_hash(b"during").to_vec(),
    });
    let left = [(&key, PbChange::Leave(pb::Leave {})), (&owner.key, revoked)];
    for (who, change) in left {
        assert!(follows.0.is_some());
        let signed = log.next(who, change);
        follows.apply(&mut log.state, &signed).unwrap();
    }
    assert!(follows.0.is_none());
}

#[test]
fn whoever_comes_by_the_invite_of_someone_banned_is_let_in() {
    let (mut log, [owner, alice, dana], _) = plans();
    let hall = log.by(&owner, channel("hall", 0)).sequence;
    log.by(&alice, invite(b"code", 0, 0));
    let mut as_before = log.clone();
    let joins = |who: &Person| join(who, b"code");
    assert!(after(&mut as_before, vec![(&dana.key, joins(&dana))], hall).is_empty());
    log.by(&owner, ban(&alice));
    let open = after(&mut log, vec![(&dana.key, joins(&dana))], hall);
    assert_eq!(open.people, [dana.id()].into());
}

/// What the side of a failover that lost had narrowed, carried over, and a
/// dispute open nothing to those let in.
#[test]
fn what_another_side_took_away_lets_nobody_in() {
    let (mut log, [owner, alice, dana], plans) = plans();
    log.admit(&owner, &dana);
    let to = Target::Channel(plans);
    let everyone = Subject::Role(EVERYONE);
    let hers = Subject::Member(alice.id());
    log.by(&owner, overwrite(to, hers, NONE, NONE));
    let mut follows = Follows::default();
    let signed = log.next(&alice.key, overwrite(to, everyone, VIEW, NONE));
    follows.apply(&mut log.state, &signed).unwrap();
    let let_in = |follows: &Follows, state: &Community| {
        let open = follows.open(state).remove(&plans);
        open.unwrap_or_default().people
    };
    assert_eq!(let_in(&follows, &log.state), [alice.id(), dana.id()].into());
    // What was allowed there is taken away; everyone sees it as they see any.
    let before = log.state.clone();
    let set = &mut log.state.channels.get_mut(&plans).unwrap().overwrites;
    set.remove(&everyone);
    log.state.head_sequence += 1;
    let entry = pb::CommunityEntry {
        sequence: log.state.head_sequence,
        author: owner.id().to_vec(),
        change: Some(PbChange::LostBranch(pb::LostBranch::default())),
        ..Default::default()
    };
    let shadow = follows.0.as_mut().unwrap();
    shadow.follow(Some(&before), &log.state, &entry, &Effect::AccessChanged);
    assert_eq!(let_in(&follows, &log.state), [alice.id(), dana.id()].into());
    let disputed = Effect::IdentityDisputed(dana.id());
    log.state.members.remove(&dana.id());
    let entry = pb::CommunityEntry {
        sequence: log.state.head_sequence + 1,
        change: Some(PbChange::RotateIdentity(pb::RotateIdentity::default())),
        ..entry
    };
    let shadow = follows.0.as_mut().unwrap();
    shadow.follow(None, &log.state, &entry, &disputed);
    assert!(!shadow.state.members.contains_key(&dana.id()));
    assert_eq!(let_in(&follows, &log.state), [alice.id()].into());
}

/// Entries that each break the rules, as many as `count`: none takes long
/// to follow, or to say who made it.
#[test]
#[ignore = "a measurement: run it with --release --nocapture"]
fn measure_many_entries_left_out_with_1000_members() {
    for count in [1000, 4000] {
        let (mut log, [owner, alice, _], _) = plans();
        let member = log.state.members[&alice.id()].clone();
        let people: Vec<PublicKey> = (0..1000).map(|_| SigningKey::generate().public()).collect();
        for who in &people {
            let mut member = member.clone();
            member.roles.clear();
            log.state.members.insert(*who, member);
        }
        let mut channels = Vec::new();
        for _ in 0..200 {
            let id = log.by(&owner, channel("ch", 0)).sequence;
            let to = Target::Channel(id);
            log.by(&owner, overwrite(to, Subject::Role(EVERYONE), NONE, VIEW));
            channels.push(id);
        }
        let mut follows = Follows::default();
        let started = std::time::Instant::now();
        for n in 0..count {
            let to = Target::Channel(channels[n % 200]);
            let who = Subject::Member(people[n * 7 % 1000]);
            let signed = log.next(&alice.key, overwrite(to, who, VIEW, NONE));
            follows.apply(&mut log.state, &signed).unwrap();
        }
        let followed = started.elapsed() / count as u32;
        let started = std::time::Instant::now();
        let open = follows.open(&log.state);
        let seen = started.elapsed();
        let by = follows.0.as_ref().unwrap().opened_by(&log.state, &open);
        assert_eq!((open.len(), by.len()), (200, 200));
        println!(
            "{count}: each followed in {followed:?}, open in {seen:?}, by whom in {:?}",
            started.elapsed() - seen
        );
    }
}

#[test]
#[ignore = "a measurement: run it with --release --nocapture"]
fn measure_a_role_gone_from_200_channels_with_1000_members() {
    let (owner, mallory) = (Person::new(), Person::new());
    let mut log = Log::found(&owner);
    log.admit(&owner, &mallory);
    let manages = Permissions::MANAGE_ROLES | VIEW;
    let keepers = log.by(&owner, role("Keepers", manages)).sequence;
    log.by(&owner, set_roles(&mallory, &[keepers]));
    let muted = log.by(&owner, role("muted", NONE)).sequence;
    let mut state = log.state;
    let member = state.members[&mallory.id()].clone();
    for _ in 0..1000 {
        let mut member = member.clone();
        member.roles = [muted].into();
        state
            .members
            .insert(SigningKey::generate().public(), member);
    }
    log.state = state;
    for _ in 0..200 {
        let to = log.by(&owner, channel("ch", 0)).sequence;
        let to = Target::Channel(to);
        log.by(&owner, overwrite(to, Subject::Role(muted), NONE, VIEW));
        log.by(&owner, overwrite(to, Subject::Role(keepers), NONE, VIEW));
    }
    let mut follows = Follows::default();
    let newcomer = Person::new();
    let entries = [
        (
            &mallory,
            PbChange::DeleteRole(pb::DeleteRole { role: muted }),
        ),
        (&owner, invite(b"code", 0, 0)),
        (&newcomer, join(&newcomer, b"code")),
        (&owner, set_roles(&newcomer, &[keepers])),
    ];
    for (by, change) in entries {
        let signed = log.next(&by.key, change);
        let started = std::time::Instant::now();
        follows.apply(&mut log.state, &signed).unwrap();
        let followed = started.elapsed();
        let open = follows.open(&log.state);
        assert_eq!(open.len(), 200);
        assert!(open.values().all(|o| o.people.len() == 1000));
        let by = follows.0.as_ref().unwrap().opened_by(&log.state, &open);
        assert_eq!(by.len(), 200);
        println!(
            "followed in {followed:?}, with who sees what in {:?}",
            started.elapsed()
        );
    }
}
