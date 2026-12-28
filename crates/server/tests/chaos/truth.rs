//! What must hold once everyone is back and all is quiet.

use std::collections::{BTreeMap, BTreeSet};

use moose_client::rich::Kind as Shown;
use moose_core::community::{ChannelKind, Community};
use moose_core::keys::PublicKey;
use moose_core::permissions::Permissions;
use moose_proto::v1::{self as pb, content::Kind};

use super::clock;
use super::device::{Device, Reference, Row, Seat};
use super::world::World;

/// How many of a channel's newest messages an app reads by itself.
const NEWEST: usize = 40;

/// Who could see each channel after each entry of a place's log.
struct Sight {
    log: Vec<BTreeMap<u64, BTreeSet<PublicKey>>>,
    now: Community,
}

/// A message as a person sees it now, with its edit and reactions; `None`:
/// it was deleted.
#[derive(Clone, Debug, PartialEq, Eq)]
struct Face {
    text: String,
    reactions: BTreeSet<(PublicKey, String)>,
}

/// The community alone: what it was before a failover stays as it was then,
/// and nobody is shown it.
fn alone(community: &Community) -> Community {
    let mut c = community.clone();
    (c.failover_base, c.carried) = (None, None);
    c
}

/// Whether it lacks a name of something it shows.
pub fn unnamed(seat: &Seat) -> bool {
    let shown = seat.engine.shown_community();
    shown.is_some_and(|c| format!("{:?}", alone(&c)).contains("\"…\""))
}

/// The text channels `who` sees.
fn sees(community: &Community, who: &PublicKey, now_s: u64) -> BTreeSet<u64> {
    let texts = community
        .channels
        .iter()
        .filter(|(_, c)| c.kind == ChannelKind::Text);
    texts
        .map(|(id, _)| *id)
        .filter(|id| {
            community
                .channel_permissions(who, *id, now_s)
                .contains(Permissions::VIEW_CHANNEL)
        })
        .collect()
}

/// Keys of names travel in messages: who shares no channel with anyone who
/// has them is told none. That nobody has them excuses nobody, unless those
/// who had them lost all their devices (`names_lost`): whoever manages the
/// community then names everything anew.
fn may_lack_names(
    community: &Community,
    seats: &[(usize, PublicKey, &Seat)],
    me: &PublicKey,
    now_s: u64,
    names_lost: bool,
) -> bool {
    let mine = sees(community, me, now_s);
    let mut named = seats
        .iter()
        .filter(|(_, _, s)| s.is_member() && !unnamed(s))
        .peekable();
    if named.peek().is_none() {
        return names_lost;
    }
    named.all(|(_, who, _)| sees(community, who, now_s).is_disjoint(&mine))
}

fn faces(
    seat: &Seat,
    channel: u64,
    community: &Community,
    lost: &BTreeSet<(usize, u64, u64)>,
) -> BTreeMap<u64, (Reference, PublicKey, Option<Face>)> {
    // What a server that was put back lost, only some still show.
    let is_lost = |id| seat.place.is_some_and(|p| lost.contains(&(p, channel, id)));
    let here = || {
        let rows = seat.rows.iter().filter(move |((c, _), _)| *c == channel);
        rows.filter(move |(_, row)| !is_lost(row.id))
    };
    let mut out = BTreeMap::new();
    // Nobody takes the word of a device its person removed.
    let counts =
        |row: &super::device::Row| community.sender_known(&row.sender, &row.device, row.time);
    for ((_, reference), row) in here().filter(|(_, row)| row.kind == Shown::Text && counts(row)) {
        // What was taken away stays away, whatever became of the device since.
        let about = |r: &&super::device::Row| {
            r.target_ref == Some(*reference)
                && (counts(r) || matches!(r.kind, Shown::Deletion { .. }))
        };
        let mut about: Vec<_> = here().map(|(_, r)| r).filter(about).collect();
        about.sort_by_key(|r| r.id);
        let own = || about.iter().filter(|r| r.sender == row.sender);
        // A message a moderator took away takes its thread with it.
        let gone = seat.gone.contains(&(channel, row.id))
            || row
                .thread
                .as_ref()
                .is_some_and(|t| seat.gone.contains(&(channel, t.id)))
            || own().any(|r| matches!(r.kind, Shown::Deletion { target } if target == row.id));
        let edit = own().rfind(|r| matches!(r.kind, Shown::Edit { target } if target == row.id));
        let mut reactions = BTreeSet::new();
        for r in &about {
            if let Shown::Reaction {
                target,
                emoji,
                remove,
            } = &r.kind
                && *target == row.id
            {
                if *remove {
                    reactions.remove(&(r.sender, emoji.clone()));
                } else {
                    reactions.insert((r.sender, emoji.clone()));
                }
            }
        }
        let text = edit.map_or(&row.text, |e| &e.text).clone();
        let face = (!gone).then_some(Face { text, reactions });
        out.insert(row.id, (*reference, row.sender, face));
    }
    out
}

impl World {
    /// Ends every fault, and lets everyone come back and catch up.
    pub async fn calm(&mut self) {
        self.tell("-- all is well again --");
        for host in &mut self.hosts {
            host.database.set(true);
            for (_, way) in &host.ways {
                way.set(true);
            }
            host.start().await;
        }
        for d in 0..self.devices.len() {
            for line in &mut self.devices[d].lines {
                line.cut = None;
                line.slow_until = 0;
            }
            if self.devices[d].away {
                self.come_back(d);
            }
        }
        self.tell_rooms();
        self.run(120_000).await;
        self.leap = 10_000;
        self.tell_rooms();
        let places: Vec<usize> = (0..self.places.len()).collect();
        for _ in 0..10 {
            self.run(60_000).await;
            self.go_on_with(&places, true).await;
            // Who was let back in just now is minutes from trying again.
            let coming = |s: &Seat| s.place.is_some() && s.is_on_its_way();
            let waits = self.devices.iter().any(|d| {
                d.seats
                    .iter()
                    .any(|s| self.counts(s) && (s.waits().is_some() || coming(s)))
            });
            // Nor does anyone follow a takeover before the server it was
            // taken from is told.
            if !waits && !self.takeovers_untold().await {
                break;
            }
        }
        self.open_threads();
        self.run(60_000).await;
        // Lacking keys are asked for again after a quarter of an hour, an
        // hour and longer (missing_keys.rs, lost.rs), and told on within
        // half an hour where nobody writes (telling.rs).
        let from = clock::now_ms();
        while !self.lacking().is_empty() && clock::now_ms() < from + 3 * 60 * 60 * 1000 {
            self.run(300_000).await;
        }
        let minutes = (clock::now_ms() - from) / 60_000;
        let lacking = self.lacking();
        if minutes > 0 {
            self.tell(format!(
                "keys came after {minutes} minutes; lacking still: {lacking:?}"
            ));
        }
        self.wrong.extend(lacking);
        // Some answers are held back for seconds.
        for _ in 0..30 {
            let asked = |d: &Device| d.lines.iter().any(|l| !l.unanswered.is_empty());
            if !self.devices.iter().any(asked) {
                break;
            }
            self.run(1_000).await;
        }
    }

    /// Whether anything is promised for what `seat` is of.
    fn counts(&self, seat: &Seat) -> bool {
        seat.place.is_none_or(|p| !self.places[p].gone)
    }

    /// Which devices lack a name of something they see, or keys of older
    /// messages.
    fn lacking(&self) -> Vec<String> {
        let now_s = clock::now_ms() / 1000;
        let mut out = Vec::new();
        for d in &self.devices {
            for s in &d.seats {
                let Some(place) = s.place.filter(|_| self.counts(s) && s.is_member()) else {
                    continue;
                };
                // Where somebody lost all their devices and nobody else who
                // may read a channel holds them, they are gone, and it is
                // said.
                let lost_all = self.lost_all.contains(&place);
                let held = |channel: &&u64| {
                    !lost_all
                        || self.sight(place).is_none_or(|sight| {
                            self.seats(place, &sight.now).iter().any(|(_, who, other)| {
                                // One who came later lacks nothing of what was
                                // before, and has none of it.
                                let more = |((c, r), row): (&(u64, Reference), &Row)| {
                                    c == *channel
                                        && !s.rows.contains_key(&(*c, *r))
                                        && !self.lost.contains(&(place, *c, row.id))
                                };
                                other.number != s.number
                                    && other.is_member()
                                    && !other.lacks.contains(channel)
                                    && other.rows.iter().any(more)
                                    && (sight.now)
                                        .channel_permissions(who, **channel, now_s)
                                        .contains(
                                            Permissions::VIEW_CHANNEL
                                                | Permissions::READ_MESSAGE_HISTORY,
                                        )
                            })
                        })
                };
                let lacks: Vec<_> = s.lacks.iter().filter(held).collect();
                if !lacks.is_empty() {
                    out.push(format!(
                        "{} still lacks keys of older messages in {place} {lacks:?}",
                        d.name
                    ));
                }
                let me = self.people[d.person].identity.public();
                if unnamed(s)
                    && self.sight(place).is_none_or(|sight| {
                        let seats = self.seats(place, &sight.now);
                        !may_lack_names(
                            &sight.now,
                            &seats,
                            &me,
                            now_s,
                            self.names_lost.contains(&place),
                        )
                    })
                {
                    out.push(format!("{} still lacks names in {place}", d.name));
                }
            }
        }
        out
    }

    /// Where each conversation is, by the longest log anyone has of it.
    pub fn find_places(&mut self) {
        for place in 0..self.places.len() {
            let seats = self
                .devices
                .iter()
                .flat_map(|d| &d.seats)
                .filter(|s| s.place == Some(place) && s.is_member());
            if let Some(seat) = seats.max_by_key(|s| s.engine.log().len()) {
                let (host, space) = seat.hub();
                self.places[place].is_at(host, space);
            }
        }
    }

    /// `None`: nothing is promised for it.
    fn sight(&self, place: usize) -> Option<Sight> {
        if self.places[place].gone {
            return None;
        }
        let seats = self
            .devices
            .iter()
            .flat_map(|d| &d.seats)
            .filter(|s| s.place == Some(place));
        let longest = seats.map(|s| s.engine.log()).max_by_key(|log| log.len())?;
        let (mut now, _) = Community::found(longest.first()?).ok()?;
        let view = |c: &Community| {
            c.channels
                .keys()
                .map(|id| (*id, c.channel_viewers(*id)))
                .collect()
        };
        let mut log = vec![view(&now)];
        for entry in &longest[1..] {
            if let Err(e) = now.apply(entry) {
                panic!("an entry of place {place}'s log doesn't apply: {e:?}");
            }
            log.push(view(&now));
        }
        Some(Sight { log, now })
    }

    /// Everything that doesn't hold.
    pub async fn check(&mut self) -> Vec<String> {
        self.find_places();
        let mut wrong = std::mem::take(&mut self.wrong);
        for d in &self.devices {
            for (host, line) in d.lines.iter().enumerate() {
                if d.base(host).is_some() && !line.signed_in {
                    wrong.push(format!("{} isn't signed in at {host}", d.name));
                }
                if !line.unanswered.is_empty() {
                    wrong.push(format!(
                        "{} was never answered: {:?}",
                        d.name, line.unanswered
                    ));
                }
            }
            for s in d.seats.iter().filter(|s| self.counts(s)) {
                if let Some(waits) = s.waits() {
                    wrong.push(format!("{} still waits in {:?}: {waits}", d.name, s.place));
                }
            }
        }
        self.check_lost(&mut wrong);
        self.check_not_for(&mut wrong);
        for place in 0..self.places.len() {
            if let Some(sight) = self.sight(place) {
                self.check_place(place, &sight, &mut wrong).await;
            }
        }
        wrong
    }

    /// The devices of members of `place`, each with its engine for it.
    fn seats(&self, place: usize, community: &Community) -> Vec<(usize, PublicKey, &Seat)> {
        let mut out = Vec::new();
        for (i, d) in self.devices.iter().enumerate() {
            let me = self.people[d.person].identity.public();
            if let Some(seat) = d.seat_of(place)
                && community.is_member(&me)
            {
                out.push((i, me, &d.seats[seat]));
            }
        }
        out
    }

    async fn check_place(&self, place: usize, sight: &Sight, wrong: &mut Vec<String>) {
        let now_s = clock::now_ms() / 1000;
        let seats = self.seats(place, &sight.now);
        let named = |d: usize| &self.devices[d].name;
        // One view of the community, by everyone.
        let whole = |c: &Community| format!("{:?}", alone(c));
        let views = |named: bool| -> Vec<(usize, Option<String>)> {
            let view = |s: &Seat| {
                if named {
                    s.engine.shown_community()
                } else {
                    s.engine.community().cloned()
                }
            };
            seats
                .iter()
                .map(|(d, _, s)| (*d, view(s).as_ref().map(whole)))
                .collect()
        };
        let (shown, sealed) = (views(true), views(false));
        let full = seats
            .iter()
            .position(|(_, _, s)| s.is_member() && !unnamed(s))
            .unwrap_or(0);
        for (i, (d, me, seat)) in seats.iter().enumerate() {
            let theirs = if unnamed(seat)
                && may_lack_names(
                    &sight.now,
                    &seats,
                    me,
                    now_s,
                    self.names_lost.contains(&place),
                ) {
                &sealed
            } else {
                &shown
            };
            let (c, first) = (&theirs[i].1, &theirs[full].1);
            if !seat.is_member() {
                wrong.push(format!(
                    "{} is locked out of {place}: its person is a member",
                    named(*d)
                ));
            } else if c != first {
                let (a, b) = (
                    first.clone().unwrap_or_default(),
                    c.clone().unwrap_or_default(),
                );
                let at = a.bytes().zip(b.bytes()).take_while(|(a, b)| a == b).count();
                let part = |s: &str| {
                    s.chars()
                        .skip(at.saturating_sub(120))
                        .take(260)
                        .collect::<String>()
                };
                wrong.push(format!(
                    "{} sees {place} otherwise than {}: ..{}.. and ..{}..",
                    named(*d),
                    named(theirs[full].0),
                    part(&b),
                    part(&a)
                ));
            }
        }
        for channel in sight.now.channels.keys().copied() {
            self.check_channel(place, channel, sight, &seats, now_s, wrong)
                .await;
        }
        self.check_leaks(place, sight, wrong);
    }

    async fn check_channel(
        &self,
        place: usize,
        channel: u64,
        sight: &Sight,
        seats: &[(usize, PublicKey, &Seat)],
        now_s: u64,
        wrong: &mut Vec<String>,
    ) {
        let reads = Permissions::VIEW_CHANNEL.union(Permissions::READ_MESSAGE_HISTORY);
        let readers: Vec<_> = seats
            .iter()
            .filter(|(_, me, s)| {
                s.is_member()
                    && sight
                        .now
                        .channel_permissions(me, channel, now_s)
                        .contains(reads)
            })
            .collect();
        let shown: Vec<_> = readers
            .iter()
            .map(|(d, _, s)| (*d, faces(s, channel, &sight.now, &self.lost)))
            .collect();
        let mut all: BTreeMap<u64, (usize, Reference, Option<Face>)> = BTreeMap::new();
        let (host, space) = (self.places[place].host, self.places[place].space);
        let kept: Vec<i64> = sqlx::query_scalar(
            "SELECT id FROM messages WHERE space = $1 AND channel = $2 AND NOT control ORDER BY id DESC LIMIT $3",
        )
        .bind(space as i64)
        .bind(channel as i64)
        .bind(NEWEST as i64)
        .fetch_all(&self.hosts[host].pool)
        .await
        .unwrap();
        let from = kept.last().copied().unwrap_or(0) as u64;
        for (d, faces) in &shown {
            for (id, (reference, _, face)) in faces.range(from..) {
                all.entry(*id).or_insert((*d, *reference, face.clone()));
            }
        }
        for (d, faces) in &shown {
            for (id, (by, reference, face)) in &all {
                let what = self.words(place, reference);
                match faces.get(id) {
                    None if face.is_none() => {}
                    // Only who saw it at the server that failed shows it.
                    None if !kept.contains(&(*id as i64)) && self.slept_through(place, reference) => {}
                    None => wrong.push(format!("{} doesn't show {id} ({what}) in {place} {channel}, which {} does", self.devices[*d].name, self.devices[*by].name)),
                    Some((other, _, theirs)) if other != reference || theirs != face => wrong.push(format!(
                        "{} shows {id} ({what}) in {place} {channel} as {theirs:?}, {} as {face:?}",
                        self.devices[*d].name, self.devices[*by].name
                    )),
                    Some(_) => {}
                }
            }
        }
    }

    /// Whatever was written arrived, or whoever wrote it was told.
    fn check_lost(&self, wrong: &mut Vec<String>) {
        for (n, sent) in self.sent.iter().enumerate() {
            // What a device had still to send goes with it.
            let Some(writer) = self.devices.iter().find(|d| d.number == sent.device) else {
                continue;
            };
            let excused = writer.seat_of(sent.place).is_none_or(|s| {
                writer.seats[s].taken_from_older || writer.seats[s].joined_after > n
            });
            let promised = !sent.unpromised && !self.places[sent.place].gone;
            if promised
                && !excused
                && sent.refused.is_none()
                && !self.seen.contains(&sent.reference)
            {
                wrong.push(format!(
                    "{:?} by {} in {} {} is lost, and nobody was told",
                    sent.text, writer.name, sent.place, sent.channel
                ));
            }
        }
    }

    /// Everyone opens every thread anyone knows of.
    fn open_threads(&mut self) {
        let mut roots: BTreeSet<(usize, u64, u64)> = BTreeSet::new();
        for s in self.devices.iter().flat_map(|d| &d.seats) {
            for ((channel, _), row) in &s.rows {
                if let (Some(place), Some(thread)) = (s.place, row.thread) {
                    roots.insert((place, *channel, thread.id));
                }
            }
        }
        for s in self.devices.iter_mut().flat_map(|d| &mut d.seats) {
            for (place, channel, root) in &roots {
                if s.place == Some(*place) && s.engine.has_newest(*channel) {
                    s.engine.load_thread(*channel, *root, 0);
                }
            }
        }
    }

    fn slept_through(&self, place: usize, reference: &Reference) -> bool {
        let mut sent = self.sent.iter();
        sent.any(|s| s.place == place && s.reference == *reference && s.slept_through)
    }

    fn words(&self, place: usize, reference: &Reference) -> String {
        let sent = self
            .sent
            .iter()
            .find(|s| s.place == place && s.reference == *reference);
        sent.map_or("not one of the story's".into(), |s| {
            format!("{:?} by {}", s.text, self.people[s.person].name)
        })
    }

    /// Nobody was shown what was written while they couldn't see the
    /// channel, unless they could later.
    fn check_leaks(&self, place: usize, sight: &Sight, wrong: &mut Vec<String>) {
        let written: BTreeMap<Reference, &super::world::Sent> = self
            .sent
            .iter()
            .filter(|s| s.place == place)
            .map(|s| (s.reference, s))
            .collect();
        for d in &self.devices {
            let Some(seat) = d.seat_of(place) else {
                continue;
            };
            for ((channel, reference), id) in &d.seats[seat].shown {
                let Some(sent) = written.get(reference) else {
                    continue;
                };
                if sent.channel != *channel {
                    wrong.push(format!(
                        "{} shows {:?} of {} in {channel}",
                        d.name, sent.text, sent.channel
                    ));
                }
                let from = (sent.head as usize).min(sight.log.len() - 1);
                let could = sight.log[from..].iter().any(|at| {
                    at.get(channel).is_some_and(|who| {
                        self.people[d.person].keys.iter().any(|k| who.contains(k))
                    })
                });
                if !could {
                    wrong.push(format!(
                        "{} shows {id} ({:?}) in {place} {channel}, never having had to see it",
                        d.name, sent.text
                    ));
                }
            }
        }
    }

    /// Every device writes in every channel it may, and everyone there reads
    /// it.
    pub async fn probe(&mut self) -> Vec<String> {
        let mut wrong = Vec::new();
        for place in 0..self.places.len() {
            let Some(sight) = self.sight(place) else {
                continue;
            };
            let now_s = clock::now_ms() / 1000;
            let writes = Permissions::VIEW_CHANNEL.union(Permissions::SEND_MESSAGES);
            for channel in sight
                .now
                .channels
                .iter()
                .filter(|(_, c)| c.kind == moose_core::community::ChannelKind::Text)
                .map(|(id, _)| *id)
                .collect::<Vec<_>>()
            {
                let seats: Vec<(usize, PublicKey)> = self
                    .seats(place, &sight.now)
                    .iter()
                    .map(|(d, me, _)| (*d, *me))
                    .collect();
                let mut probes = Vec::new();
                for (d, me) in &seats {
                    if sight
                        .now
                        .channel_permissions(me, channel, now_s)
                        .contains(writes)
                    {
                        let body = format!("probe of {}", self.devices[*d].name);
                        let text = pb::Text {
                            body,
                            ..Default::default()
                        };
                        match self.say(*d, place, channel, Kind::Text(text), None) {
                            Some(reference) => probes.push((*d, reference)),
                            None => wrong.push(format!(
                                "{} can't write in {place} {channel}",
                                self.devices[*d].name
                            )),
                        }
                    }
                }
                self.run(3_000).await;
                let missing = |w: &World| {
                    let mut out = Vec::new();
                    for (reader, me) in &seats {
                        if !sight
                            .now
                            .channel_permissions(me, channel, now_s)
                            .contains(Permissions::VIEW_CHANNEL)
                        {
                            continue;
                        }
                        for (writer, reference) in &probes {
                            let seat = w.devices[*reader]
                                .seat_of(place)
                                .map(|s| &w.devices[*reader].seats[s]);
                            if !seat.is_some_and(|s| s.shown.contains_key(&(channel, *reference))) {
                                out.push(format!(
                                    "{} doesn't read {} in {place} {channel}",
                                    w.devices[*reader].name, w.devices[*writer].name
                                ));
                            }
                        }
                    }
                    out
                };
                for _ in 0..12 {
                    if missing(self).is_empty() {
                        break;
                    }
                    self.run(5_000).await;
                }
                let still = missing(self);
                if !still.is_empty() {
                    for (writer, reference) in &probes {
                        let sent = self.sent.iter().find(|s| s.reference == *reference);
                        let what = format!(
                            "{}'s probe in {place} {channel}: seen {}, refused {:?}; lately\n    {}",
                            self.devices[*writer].name,
                            self.seen.contains(reference),
                            sent.and_then(|s| s.refused.clone()),
                            Vec::from(self.devices[*writer].lately.clone()).join("\n    "),
                        );
                        self.tell(what);
                    }
                }
                wrong.extend(still);
            }
        }
        // The devices of one call hear each other.
        self.tell_rooms();
        self.run(30_000).await;
        let mut calls: BTreeMap<(usize, u64), Vec<_>> = BTreeMap::new();
        for d in &self.devices {
            for s in d.seats.iter().filter(|s| s.is_member() && self.counts(s)) {
                for channel in &s.calls {
                    let ring = s.keys.get(channel).cloned().unwrap_or_default();
                    calls
                        .entry((s.place.unwrap(), *channel))
                        .or_default()
                        .push((d.name.clone(), s.engine.device_key(), ring));
                }
            }
        }
        for (call, devices) in calls {
            for (from, who, sends) in &devices {
                for (to, _, ring) in devices.iter().filter(|(_, d, _)| d != who) {
                    let heard = |(slot, key)| ring.opens.get(&(*who, slot)) == Some(&key);
                    if !sends.sends_by.is_some_and(heard) {
                        wrong.push(format!("{to} can't hear {from} in the call {call:?}"));
                    }
                }
            }
        }
        wrong
    }

    /// Ten minutes in which nobody does anything cost few requests, and what
    /// each device saves stays small.
    pub async fn idle(&mut self) -> Vec<String> {
        let mut wrong = Vec::new();
        let count = |w: &World| {
            w.devices
                .iter()
                .map(|d| d.requests.clone())
                .collect::<Vec<_>>()
        };
        let before = count(self);
        let refused: Vec<_> = self.devices.iter().map(|d| d.refused.clone()).collect();
        self.run(600_000).await;
        for (d, before) in self.devices.iter().zip(refused) {
            for (of @ (space, what), n) in &d.refused {
                let more = n - before.get(of).copied().unwrap_or(0);
                // A conversation that a restore broke may go on asking.
                let broken = |s: &Seat| s.space == *space && !self.counts(s);
                if d.seats.iter().any(broken) {
                    continue;
                }
                // Being told nothing is what keeps a connection open.
                if more > 5 && !what.starts_with("GetHead") {
                    wrong.push(format!(
                        "{} asked much, though refused {more} times in ten idle minutes: {what}",
                        d.name
                    ));
                }
            }
        }
        for (d, (before, after)) in self.devices.iter().zip(before.iter().zip(count(self))) {
            let more: BTreeMap<&str, u64> = after
                .iter()
                .map(|(name, n)| (*name, n - before.get(name).copied().unwrap_or(0)))
                .filter(|(_, n)| *n > 0)
                .collect();
            // A call's keys are made anew every few minutes.
            let calls = d.seats.iter().map(|s| s.calls.len()).sum::<usize>();
            if more.values().sum::<u64>() > 40 + 10 * d.seats.len() as u64 + 100 * calls as u64 {
                wrong.push(format!(
                    "{} asked much in ten idle minutes: {more:?}; lately:\n    {}",
                    d.name,
                    Vec::from(d.lately.clone()).join("\n    ")
                ));
            }
            for s in &d.seats {
                let size = s.engine.snapshot().len();
                if size > 1_500_000 {
                    wrong.push(format!("{} saves {size} bytes of {:?}", d.name, s.place));
                }
            }
        }
        wrong
    }
}
