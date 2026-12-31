//! Who has this device's frame key in a call, and whose it has: the rules of
//! docs/design/0014-call-keys.md, for one call, without the engine around them.
//!
//! Between two devices nothing is an event that has to arrive. Each pair has a
//! state (what the giver wants the listener to hold), which is said until the
//! listener confirms it, and [`CallKeys::step`] works out from what there is now
//! what is still to be said. So whatever is lost, doubled, late or made up, the
//! next look at it puts right.
//!
//! What is to be done outside is left in [`CallKeys::puts`], [`CallKeys::out`],
//! [`CallKeys::lacks`] and [`CallKeys::people`].

use std::collections::{BTreeMap, BTreeSet, VecDeque};

use moose_core::call_keys::{
    self, Ask, Asked, FrameKey, Giving, Hearing, KeyList, Party, Place, Refused, SLOTS, Stay, slot,
};
use moose_core::community::{Hash, Id};
use moose_core::keys::{PublicKey, SigningKey, random_bytes};
use moose_proto::Message as _;
use moose_proto::v1 as pb;

use crate::outbox::sealed::random_below;

/// This device goes over to a key it gave out once all who hear it now have
/// confirmed that, though not sooner than the first, so that their apps have put
/// it in, nor later than the second after the server took it, or the third after
/// it was made, so that nobody can hold it up.
const SWITCH_LEAST_MS: u64 = 200;
const SWITCH_WAIT_MS: u64 = 2_000;
const SWITCH_MOST_MS: u64 = 4_000;
/// How long a listener keeps a sender's earlier keys, and how long void ones.
const EARLIER_KEPT_MS: u64 = 5_000;
const VOID_KEPT_MS: u64 = 1_000;
/// How long a device that left the room keeps what it has.
pub const LEFT_GRACE_MS: u64 = 10_000;
/// After how long a frame key or a pair key is replaced: some time from the
/// first to the second, for each at another time.
pub const RENEW_MS: u64 = 240_000;
const RENEW_WITHIN_MS: u64 = 60_000;
/// How long a sender's keys serve after this device made the last ask that it
/// answered, and a listener's pair key after it was set up.
pub const EXPIRE_MS: u64 = 360_000;
/// How many changes of this device's key there are at once, and then one in so
/// long, but for those that take it from somebody who may no longer hear the call.
const CHANGES: (u64, u64) = (4, 2_000);
/// And between two for those who left.
const LEFT_EVERY_MS: u64 = 10_000;
/// How many earlier boxes a late confirmation is still known by.
const BOXES_KNOWN: usize = 8;
/// How many changes one member's devices cause by coming in: so many at once,
/// and then one in so long.
const COMES: (u64, u64) = (3, 10_000);
/// The same for how many asks of theirs are answered with a new pair key.
const ANSWERS: (u64, u64) = (12, 1_000);
/// And for how often a new ask goes to one of them before its time, as its frames
/// don't open or it came in anew.
const ANEW: (u64, u64) = (6, 2_000);
/// How many devices of one member are each told things again at the full pace, and
/// count among those a thin line is busy with. Of more, each waits longer.
const FULL_PACE: u64 = 4;
/// How long after each time something was said it is said again, where nothing
/// shows that it arrived.
const AGAIN_MS: [u64; 3] = [1_000, 1_500, 2_000];
/// The least time between two answers with the same setup.
const SETUP_AGAIN_MS: u64 = 2_000;
/// And between two asks where the other shows itself.
const AT_ONCE_AGAIN_MS: u64 = 1_000;
/// While answers of others keep coming and so many are still to come, a thin line
/// is busy with those: an ask is said again only once there was nothing for as
/// long as all of them take there, as the last large request tells, and this at
/// the most, though so long after it was made in any case.
const BUSY_WITH: usize = 8;
const BUSY_MS: u64 = 3_000;
/// About what an answer takes, and what a request has to for its time to tell how
/// wide the line is: a smaller one's is mostly the way there and back.
const ANSWER_BYTES: u64 = 1_800;
const LARGE_BYTES: u64 = 20_000;
const BUSY_MOST_MS: u64 = 15_000;
/// How long an ask waits for its sender to be in the room, or in the log, and how
/// many of one member's devices do.
const ASK_KEPT_MS: u64 = 30_000;
const ASKS_KEPT: usize = 50;
/// How often the server is asked for entries that others say they hold.
const LACKS_EVERY_MS: u64 = 3_000;
/// How long an ask of this device's stays the same.
const ASK_SERVES_MS: u64 = 300_000;
/// How often it is looked whether the log is there that says who may be here.
const LOOK_AGAIN_MS: u64 = 500;
/// How long somebody has to be heard before it counts as heard again.
const HEARD_AGAIN_MS: u64 = 2_000;
/// How long one of two hasn't heard the other before anybody is told.
pub const UNHEARD_MS: u64 = 5_000;

/// How often something may happen: some times at once, then once in so long.
#[derive(Clone, Copy, Default)]
struct Pace {
    full_at: u64,
}

impl Pace {
    fn next(self, (at_once, every): (u64, u64)) -> u64 {
        self.full_at.saturating_sub((at_once - 1) * every)
    }

    fn take(&mut self, (_, every): (u64, u64), now: u64) {
        self.full_at = self.full_at.max(now) + every;
    }
}

/// `key` goes into `slot` of `device`'s keys in LiveKit's keyring. The last one
/// for this device is what it sends by.
#[derive(Clone, PartialEq, Eq)]
pub struct Put {
    pub device: PublicKey,
    pub slot: u8,
    pub key: [u8; call_keys::KEY_BYTES],
}

impl std::fmt::Debug for Put {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "Put({:?}, {})", self.device, self.slot)
    }
}

/// Somebody LiveKit lists in the room, with what has been so for a while.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Person {
    pub device: PublicKey,
    /// Whose it is, where the log says.
    pub identity: Option<PublicKey>,
    /// The log doesn't let it in: this device's sound doesn't go to it.
    pub shut_out: bool,
    /// This device can't hear it.
    pub unheard: bool,
    /// It may not hear this device: it hasn't confirmed the key.
    pub unhearing: bool,
}

/// How things are around the call at one step.
pub struct Around<'a> {
    pub now: u64,
    /// The devices that this device's own log lets into the call, and whose.
    pub allowed: &'a BTreeMap<PublicKey, PublicKey>,
    /// Whom LiveKit lists in the room, but for this device.
    pub room: &'a BTreeSet<PublicKey>,
    /// This device has its connection to LiveKit, so that it sees the room.
    pub in_room: bool,
    /// It has one to the server that passes its messages on.
    pub connected: bool,
    /// Its log is as new as the server's.
    pub current: bool,
    /// The log's entries' hashes, by sequence.
    pub log: &'a dyn Fn(Id) -> Option<Hash>,
    pub head: (Id, Hash),
    pub device: &'a SigningKey,
}

impl Around<'_> {
    /// Whether `device` gets keys: the log lets it in and the room lists it.
    fn lets_in(&self, device: &PublicKey) -> bool {
        self.in_room && self.allowed.contains_key(device) && self.room.contains(device)
    }
}

/// A frame key this device sends by, or will.
struct Own {
    key: FrameKey,
    /// Who is to have it, and whose devices those are.
    holders: BTreeMap<PublicKey, PublicKey>,
    made: u64,
    /// After how long it is replaced.
    lasts: u64,
    /// It is on its way to the server, and when that took it.
    leaves: bool,
    given: Option<u64>,
}

impl Own {
    /// Nobody has it: it is as if made now.
    fn lost(&mut self, now: u64) {
        (self.made, self.leaves, self.given) = (now, false, None);
    }
}

/// The numbers of the keys in a list, and below which they are void.
type Content = (Vec<u64>, u64);

/// A pair key by which another gets this device's keys.
struct To {
    giving: Giving,
    made: u64,
    /// The listener's stay that it is for.
    stay: Stay,
    /// The highest number of a key that the listener confirmed.
    holds: Option<u64>,
    /// The last boxes, each with the highest number of a key in it.
    boxes: VecDeque<(u64, u64)>,
    /// The newest list for it, as sent; said until it is confirmed.
    said: Option<Said>,
    setup_at: Option<u64>,
}

struct Said {
    content: Content,
    sealed: pb::CallKeyBox,
    confirmed: bool,
    again: Again,
}

/// When something was said, and how often.
#[derive(Clone, Copy, Default)]
struct Again {
    last: Option<u64>,
    times: usize,
    /// It is on its way to the server, and counts from when that took it.
    leaves: bool,
}

impl Again {
    /// `slower` times as long as usual.
    fn due(&self, slower: u64) -> u64 {
        let wait = AGAIN_MS[self.times.saturating_sub(1).min(AGAIN_MS.len() - 1)];
        self.last.map_or(0, |last| last + wait * slower)
    }

    fn said(&mut self, now: u64) {
        self.last = Some(now);
        self.times += 1;
        self.leaves = true;
    }
}

/// All pair keys of one listener: the newest, and until that is confirmed the
/// one before, which was.
struct Listener {
    newest: To,
    before: Option<To>,
    /// It asked once more: it may lack the setup.
    wants_setup: bool,
}

/// An ask of this device's that isn't answered.
struct Open {
    asked: Asked,
    made: u64,
    again: Again,
}

/// What this device knows of another that it hears or wants to.
struct Heard {
    /// Whose it is.
    of: PublicKey,
    hearing: Option<Hearing>,
    /// Its keys, by number, each with when it goes.
    keys: BTreeMap<u64, (FrameKey, Option<u64>)>,
    /// When this device made the ask that `hearing` answers.
    made: u64,
    /// The same of the last from which it got a list, by which all of these lapse.
    /// Nothing else counts, no answer without a list either: the server may pass
    /// on what it likes.
    fresh: u64,
    open: Option<Open>,
    /// When the next ask is made, where none is open.
    ask_at: u64,
    /// The highest number an ask of this device to it had, as it says.
    above: u64,
    /// It is to be told what this device holds.
    confirm: bool,
    /// Its frames come and don't open.
    blind: bool,
}

impl Heard {
    fn new(of: PublicKey) -> Self {
        Self {
            of,
            hearing: None,
            keys: BTreeMap::new(),
            made: 0,
            fresh: 0,
            open: None,
            ask_at: 0,
            above: 0,
            confirm: false,
            blind: false,
        }
    }
}

/// Since when one of two hasn't heard the other.
#[derive(Default, Clone, Copy)]
struct Since {
    unheard: Option<u64>,
    /// Since when it seems to be heard again: a key that came may be one it
    /// doesn't send by yet, which only its frames show.
    opens: Option<u64>,
    unhearing: Option<u64>,
    shut_out: Option<u64>,
}

pub struct CallKeys {
    me: Party,
    place: Place,
    stay: Stay,
    own: Option<Own>,
    next: Option<Own>,
    /// The last number given to a key of this device.
    number: u64,
    /// Keys of this device below this number are void.
    void_below: u64,
    changes: Pace,
    changed_for_left: Option<u64>,
    comes: BTreeMap<PublicKey, Pace>,
    /// Since when those who have keys of this device, or it theirs, aren't in the
    /// room.
    left: BTreeMap<PublicKey, u64>,
    listeners: BTreeMap<PublicKey, Listener>,
    /// The newest ask of each that isn't answered yet, and since when.
    asks: BTreeMap<PublicKey, (Ask, u64)>,
    /// The highest number an ask of each had.
    asked: BTreeMap<PublicKey, u64>,
    /// These by member, as `comes` is.
    answers: BTreeMap<PublicKey, Pace>,
    anew: BTreeMap<PublicKey, Pace>,
    /// How many devices each member has in the room.
    crowd: BTreeMap<PublicKey, u64>,
    /// Whom the server passes nothing on to before then.
    held_back: BTreeMap<PublicKey, u64>,
    heard: BTreeMap<PublicKey, Heard>,
    /// When somebody last answered an ask.
    answered: u64,
    /// How long how many bytes last took to the server on this connection.
    line: Option<(u64, u64)>,
    since: BTreeMap<PublicKey, Since>,
    connected: bool,
    in_room: bool,
    /// Something is on its way to the server, or was sent just now: nothing else
    /// goes before it took that.
    sending: Vec<PublicKey>,
    sent_at: u64,
    sent_bytes: u64,
    /// Who is in the room, as last said; None while this device doesn't see it.
    told: Option<Vec<Person>>,
    /// When `lacks` may be said next.
    lacks_at: u64,
    /// When there is something to do next.
    pub wakes: Option<u64>,
    pub puts: Vec<Put>,
    /// For the server to pass on, all at once: then nothing more goes until
    /// [`CallKeys::passed_on`].
    pub out: BTreeMap<PublicKey, pb::CallKeyMessage>,
    /// Who is in the room, where that changed or this device sees it again.
    pub people: Option<Vec<Person>>,
    /// Somebody holds entries that this device's log lacks: they are to be
    /// fetched from the server.
    pub lacks: bool,
}

impl CallKeys {
    pub fn new(me: Party, place: Place) -> Self {
        Self {
            me,
            place,
            stay: random_bytes(),
            own: None,
            next: None,
            number: 0,
            void_below: 0,
            changes: Pace::default(),
            changed_for_left: None,
            comes: BTreeMap::new(),
            left: BTreeMap::new(),
            listeners: BTreeMap::new(),
            asks: BTreeMap::new(),
            asked: BTreeMap::new(),
            answers: BTreeMap::new(),
            anew: BTreeMap::new(),
            crowd: BTreeMap::new(),
            held_back: BTreeMap::new(),
            heard: BTreeMap::new(),
            answered: 0,
            line: None,
            since: BTreeMap::new(),
            connected: false,
            in_room: false,
            sending: vec![],
            sent_at: 0,
            sent_bytes: 0,
            told: None,
            lacks_at: 0,
            wakes: Some(0),
            puts: vec![],
            out: BTreeMap::new(),
            people: None,
            lacks: false,
        }
    }

    /// `sent` came from `from`. The step after it does what follows from it.
    pub fn got(&mut self, from: Party, sent: pb::CallKeyMessage, now: u64) {
        if from.device == self.me.device {
            return;
        }
        if let Some(ask) = &sent.ask {
            self.got_ask(from, ask, now);
        }
        if let Some(setup) = &sent.setup {
            self.got_setup(from.device, setup, now);
        }
        for sealed in sent.boxes.iter().take(2) {
            self.got_box(from.device, sealed, now);
        }
        for said in sent.confirmed.iter().take(2) {
            self.got_confirmed(from.device, said, now);
        }
        // It is there: what it was asked while it wasn't, it is asked at once.
        let after = AT_ONCE_AGAIN_MS * self.slower(&from.identity);
        if !self.asks_many()
            && let Some(open) = self
                .heard
                .get_mut(&from.device)
                .and_then(|h| h.open.as_mut())
            && open.again.last.is_some_and(|t| now >= t + after)
        {
            open.again.last = None;
        }
        self.wakes = Some(0);
    }

    fn got_ask(&mut self, from: Party, signed: &pb::Signed, now: u64) {
        // The same once more, or one from before: what it was answered shows its
        // sender the highest number there was.
        let Ok(ask) = Ask::read(signed, self.place, from, self.me) else {
            return;
        };
        let before = self.asked.get(&from.device);
        if before.is_some_and(|before| ask.number <= *before) {
            if let Some((_, since)) = (self.asks.get_mut(&from.device))
                .filter(|(waiting, _)| waiting.number == ask.number)
            {
                *since = now;
            } else if let Some(listener) = self.listeners.get_mut(&from.device) {
                listener.wants_setup = true;
            }
            return;
        }
        if let Some(heard) = self.heard.get_mut(&from.device)
            && heard.hearing.as_ref().is_some_and(|h| h.stay != ask.stay)
        {
            // It came in anew, with none of the keys it had.
            let pace = self.anew.entry(from.identity).or_default();
            let at = pace.next(ANEW).max(now);
            if at < heard.ask_at {
                heard.ask_at = at;
                pace.take(ANEW, now);
            }
        }
        let theirs = (self.asks.values()).filter(|(a, _)| a.listener.identity == from.identity);
        if theirs.count() < ASKS_KEPT || self.asks.contains_key(&from.device) {
            self.asked.insert(from.device, ask.number);
            self.asks.insert(from.device, (ask, now));
        }
    }

    fn got_setup(&mut self, from: PublicKey, setup: &pb::Signed, now: u64) {
        let Some(heard) = self.heard.get_mut(&from) else {
            return;
        };
        let Some(open) = &heard.open else { return };
        match open.asked.answered(setup) {
            Ok(hearing) => {
                let anew = heard
                    .hearing
                    .as_ref()
                    .is_some_and(|h| h.stay != hearing.stay);
                heard.hearing = Some(hearing);
                heard.made = open.made;
                heard.ask_at = open.made + RENEW_MS + random_below(RENEW_WITHIN_MS);
                heard.open = None;
                self.answered = now;
                if anew {
                    // It counts its keys from the start again.
                    heard.keys.clear();
                }
                if heard.keys.is_empty() {
                    heard.fresh = heard.made;
                }
                if anew {
                    self.scrub(from);
                }
            }
            // An ask of this device's had that number before its clock was set
            // back.
            Err(Refused::Unasked(number)) if number > open.asked.number => {
                heard.above = heard.above.max(number);
                heard.open = None;
                heard.ask_at = now;
            }
            Err(_) => {}
        }
    }

    fn got_box(&mut self, from: PublicKey, sealed: &pb::CallKeyBox, now: u64) {
        let Some(heard) = self.heard.get_mut(&from) else {
            return;
        };
        let Some(hearing) = &mut heard.hearing else {
            return;
        };
        match hearing.open(sealed) {
            Ok(list) => {
                (heard.confirm, heard.blind) = (true, false);
                heard.fresh = heard.made;
                self.take_list(from, list, now);
            }
            // Its sender doesn't know yet that this device has it.
            Err(Refused::Old) => heard.confirm = true,
            Err(_) => {}
        }
    }

    fn take_list(&mut self, from: PublicKey, list: KeyList, now: u64) {
        let Some(heard) = self.heard.get_mut(&from) else {
            return;
        };
        let newest = list.keys.last().map_or(0, |k| k.number);
        for key in list.keys {
            // One slot, one key.
            (heard.keys).retain(|&n, _| slot(n) != slot(key.number) || n == key.number);
            self.puts.push(put(from, key.number, *key.key));
            heard.keys.insert(key.number, (key, None));
        }
        for (number, (_, goes)) in &mut heard.keys {
            let kept = match *number {
                n if n < list.void_below => VOID_KEPT_MS,
                n if n < newest => EARLIER_KEPT_MS,
                _ => continue,
            };
            *goes = Some(goes.unwrap_or(u64::MAX).min(now + kept));
        }
    }

    fn got_confirmed(&mut self, from: PublicKey, said: &pb::CallKeyConfirmed, now: u64) {
        let Some(listener) = self.listeners.get_mut(&from) else {
            return;
        };
        let pairs = [Some(&mut listener.newest), listener.before.as_mut()];
        let mut newest_confirmed = false;
        for (i, to) in pairs.into_iter().flatten().enumerate() {
            if !to.giving.is_confirmed(said) {
                continue;
            }
            let known = to.boxes.iter().find(|(number, _)| *number == said.number);
            to.holds = to.holds.max(known.map(|(_, key)| *key));
            if let Some(sent) = &mut to.said {
                if sent.sealed.number == said.number {
                    sent.confirmed = true;
                } else if sent.again.last.is_some_and(|t| now >= t + AT_ONCE_AGAIN_MS) {
                    // It says what it holds, and that isn't the newest.
                    sent.again = Again::default();
                }
            }
            newest_confirmed |= i == 0;
        }
        if newest_confirmed {
            listener.before = None;
        }
    }

    /// The server took what was last sent: from now on it counts as said. It
    /// passed nothing on to those `later`, and does so again only in `wait` ms.
    pub fn passed_on(&mut self, later: &[PublicKey], wait: u64, now: u64) {
        let sent = std::mem::take(&mut self.sending);
        if self.sent_bytes >= LARGE_BYTES {
            self.line = Some((now.saturating_sub(self.sent_at), self.sent_bytes));
        }
        if let Some(next) = self.next.as_mut().filter(|next| next.leaves) {
            next.given.get_or_insert(now);
        }
        for device in later {
            self.held_back.insert(*device, now + wait);
            self.unsaid(Some(device));
        }
        for device in sent {
            // On its way only now, where the line up is thin.
            for said in self.said_to(&device).filter(|said| said.leaves) {
                (said.last, said.leaves) = (Some(now), false);
            }
        }
        self.wakes = Some(0);
    }

    /// The server passed none of it on, and is asked again in `wait` ms.
    pub fn refused(&mut self, wait: u64, now: u64) {
        let all = std::mem::take(&mut self.sending);
        self.passed_on(&all, wait, now);
    }

    /// Whether somebody's grace runs, by a clock that must be looked at.
    pub fn waits(&self) -> bool {
        !self.left.is_empty()
    }

    /// What was said to `device` and isn't known to have arrived.
    fn said_to(&mut self, device: &PublicKey) -> impl Iterator<Item = &mut Again> {
        let lists = (self.listeners.get_mut(device).into_iter())
            .flat_map(|l| [Some(&mut l.newest), l.before.as_mut()])
            .flatten()
            .filter_map(|to| to.said.as_mut())
            .map(|said| &mut said.again);
        let ask = self.heard.get_mut(device).and_then(|h| h.open.as_mut());
        lists.chain(ask.map(|open| &mut open.again))
    }

    /// What was said, to `device` or to all, is lost.
    fn unsaid(&mut self, device: Option<&PublicKey>) {
        let of = |d: &PublicKey| device.is_none_or(|device| device == d);
        for (_, listener) in self.listeners.iter_mut().filter(|(d, _)| of(d)) {
            // The setup may have gone with it, and without that no box opens.
            listener.wants_setup |= listener.newest.holds.is_none();
            for to in [Some(&mut listener.newest), listener.before.as_mut()]
                .into_iter()
                .flatten()
            {
                if let Some(said) = &mut to.said {
                    said.again = Again::default();
                }
                to.setup_at = None;
            }
        }
        for (_, heard) in self.heard.iter_mut().filter(|(d, _)| of(d)) {
            heard.confirm = heard.hearing.is_some();
            if let Some(open) = &mut heard.open {
                open.again = Again::default();
            }
        }
    }

    /// Frames of `device` have come for a second and none could be opened, or
    /// they can again (`blind` is false). Said each second while it is so.
    pub fn blind_to(&mut self, device: &PublicKey, blind: bool, now: u64) {
        let Some(heard) = self.heard.get_mut(device) else {
            return;
        };
        heard.blind = blind;
        if blind && heard.open.is_none() {
            let pace = self.anew.entry(heard.of).or_default();
            if now >= pace.next(ANEW) {
                pace.take(ANEW, now);
                heard.ask_at = now;
            }
        }
        self.wakes = Some(0);
    }

    /// The device slept, or its clock leapt: who left and came back meanwhile
    /// shows only once LiveKit tells.
    pub fn slept(&mut self, now: u64) {
        self.left.values_mut().for_each(|since| *since = now);
        // What opens now is to be seen anew.
        self.heard
            .values_mut()
            .for_each(|heard| heard.blind = false);
    }

    /// Does all there is to do at `around.now`.
    pub fn step(&mut self, around: &Around) {
        let mut due = Due(None);
        self.see_room(around);
        self.forget(around, &mut due);
        self.answer(around, &mut due);
        self.change(around, &mut due);
        self.say(around, &mut due);
        self.drop_earlier(around.now, &mut due);
        self.tell_people(around, &mut due);
        // Never at once again, whatever is still due.
        self.wakes = due.0.map(|at| at.max(around.now + 1));
    }

    fn see_room(&mut self, around: &Around) {
        let now = around.now;
        if around.connected && !self.connected {
            // What went either way as the connection broke off is lost.
            self.unsaid(None);
            self.line = None;
            if let Some(next) = &mut self.next {
                next.lost(now);
            }
        }
        if !around.connected {
            self.sending.clear();
        }
        if around.in_room && !self.in_room {
            // Whoever isn't there may only be on their way back too.
            self.slept(now);
        }
        (self.connected, self.in_room) = (around.connected, around.in_room);
        if !around.in_room {
            return;
        }
        let holders = [&self.own, &self.next];
        let holders = holders
            .into_iter()
            .flatten()
            .flat_map(|own| own.holders.keys());
        let known: BTreeSet<PublicKey> = holders.chain(self.heard.keys()).copied().collect();
        self.left
            .retain(|d, _| known.contains(d) && !around.room.contains(d));
        for device in known.difference(around.room) {
            self.left.entry(*device).or_insert(now);
        }
        self.crowd.clear();
        for device in around.room {
            if let Some(of) = around.allowed.get(device) {
                self.heard.entry(*device).or_insert_with(|| Heard::new(*of));
                *self.crowd.entry(*of).or_default() += 1;
            }
        }
    }

    /// Whoever the log doesn't let in any more, or who left, or was silent for
    /// long: their keys go.
    fn forget(&mut self, around: &Around, due: &mut Due) {
        let (now, allowed) = (around.now, around.allowed);
        let mut gone = vec![];
        for (device, heard) in &mut self.heard {
            let left = self.left.get(device).filter(|_| around.in_room);
            let stays = left.is_none_or(|t| now < t + LEFT_GRACE_MS);
            left.into_iter().for_each(|t| due.at(t + LEFT_GRACE_MS));
            if !allowed.contains_key(device) || !stays {
                gone.push((*device, true));
            } else if heard.hearing.is_some() || !heard.keys.is_empty() {
                match heard.fresh + EXPIRE_MS {
                    lapses if now >= lapses => {
                        heard.keys.clear();
                        heard.hearing = None;
                        heard.ask_at = now;
                        gone.push((*device, false));
                    }
                    lapses => due.at(lapses),
                }
            }
        }
        for (device, forgets) in gone {
            if forgets {
                self.heard.remove(&device);
            }
            self.scrub(device);
        }
        // Whoever left asks no more, and what this device holds of theirs opens
        // the boxes they were given.
        self.listeners.retain(|d, listener| {
            let lapses = |to: &To| to.made + EXPIRE_MS;
            listener.before.take_if(|to| now >= lapses(to));
            let stays = allowed.contains_key(d) && now < lapses(&listener.newest);
            if stays {
                due.at(lapses(&listener.newest));
            }
            stays
        });
        self.asks.retain(|_, (_, since)| now < *since + ASK_KEPT_MS);
        // The number of an ask that nothing is left of counts no more: a clock that
        // was wrong may have made it.
        let (listeners, asks) = (&self.listeners, &self.asks);
        self.asked
            .retain(|d, _| listeners.contains_key(d) || asks.contains_key(d));
        self.held_back.retain(|_, until| now < *until);
        self.comes.retain(|_, pace| now < pace.full_at);
        self.answers.retain(|_, pace| now < pace.full_at);
        self.anew.retain(|_, pace| now < pace.full_at);
    }

    fn scrub(&mut self, device: PublicKey) {
        for number in 0..SLOTS {
            self.puts.push(put(device, number, random_bytes()));
        }
    }

    /// Sets up a pair key with each that asked and may have one.
    fn answer(&mut self, around: &Around, due: &mut Due) {
        if !around.connected {
            return;
        }
        let now = around.now;
        let ready: Vec<PublicKey> = (self.asks.iter())
            .filter(|(d, (ask, _))| {
                around.lets_in(d) && around.allowed.get(d) == Some(&ask.listener.identity)
            })
            .map(|(d, _)| *d)
            .collect();
        for device in ready {
            let (ask, _) = &self.asks[&device];
            // It holds an entry this device lacks, or follows another log.
            let (at, hash) = ask.head;
            let ours = (around.log)(at);
            if ours != Some(hash) {
                if ours.is_none() && now >= self.lacks_at {
                    self.lacks = true;
                    self.lacks_at = now + LACKS_EVERY_MS;
                }
                if ours.is_none() {
                    due.at(self.lacks_at);
                }
                continue;
            }
            let pace = self.answers.entry(ask.listener.identity).or_default();
            if now < pace.next(ANSWERS) {
                due.at(pace.next(ANSWERS));
                continue;
            }
            pace.take(ANSWERS, now);
            let mine = (self.me, self.stay);
            let set_up = call_keys::set_up(around.device, self.place, mine, ask);
            let stay = ask.stay;
            self.asks.remove(&device);
            let Ok(giving) = set_up else { continue };
            let newest = To {
                giving,
                made: now,
                stay,
                holds: None,
                boxes: VecDeque::new(),
                said: None,
                setup_at: None,
            };
            let known = self.listeners.remove(&device);
            let before = known.and_then(|known| {
                // Until the new one is confirmed, what it had serves on.
                match known.newest.holds {
                    Some(_) => Some(known.newest),
                    None => known.before,
                }
            });
            let before = before.filter(|to| to.stay == stay);
            let listener = Listener {
                newest,
                before,
                wants_setup: true,
            };
            self.listeners.insert(device, listener);
        }
    }

    /// Makes a new key of this device's where one is due, and goes over to it.
    fn change(&mut self, around: &Around, due: &mut Due) {
        let now = around.now;
        // Who can be given one now.
        let mut reached: BTreeMap<PublicKey, PublicKey> = (self.listeners.keys())
            .filter(|d| around.connected && around.lets_in(d))
            .map(|d| (*d, around.allowed[d]))
            .collect();
        let holders = [&self.own, &self.next];
        let holders = holders.into_iter().flatten().flat_map(|own| &own.holders);
        let lost: BTreeSet<PublicKey> = holders
            .filter(|(device, of)| around.allowed.get(device) != Some(of))
            .map(|(_, of)| *of)
            .collect();
        // Without a steady connection it can't go over to a next one. By then nobody
        // has it any more who wasn't given it anew.
        let spent = (self.own.as_ref()).map(|own| own.made + own.lasts + EXPIRE_MS);
        if let Some(at) = spent {
            due.at(at.max(now + 1));
        }
        if self.own.is_none() || !lost.is_empty() || spent.is_some_and(|at| now >= at) {
            // At once, and nothing more under what they have. Whose device lost
            // the right, their others come in anew: else one member could have
            // everybody do this once for each device they have.
            reached.retain(|_, of| !lost.contains(of));
            self.next = None;
            let own = self.new_key(reached, now);
            self.puts
                .push(put(self.me.device, own.key.number, *own.key.key));
            self.void_below = own.key.number;
            self.own = Some(own);
        } else if let Some(next) = &mut self.next {
            if !around.connected {
                // Nobody can be given it, and all go on hearing the one in use.
                return;
            }
            // Nothing was sent under it yet, so whoever came meanwhile gets it too.
            next.holders.extend(&reached);
            let number = next.key.number;
            // Whoever doesn't hear it now has nothing to miss.
            let now_by = self.own.as_ref().map(|own| own.key.number);
            let all = (next.holders.keys())
                .filter(|d| around.lets_in(d))
                .filter_map(|d| self.listeners.get(d))
                .filter(|l| l.holds() >= now_by)
                .all(|l| l.holds() >= Some(number));
            let most = next.made + SWITCH_MOST_MS;
            let at = match next.given {
                _ if all => next.made + SWITCH_LEAST_MS,
                Some(given) => most.min(given + SWITCH_WAIT_MS),
                None => most,
            };
            if now < at {
                return due.at(at);
            }
            self.puts.push(put(self.me.device, number, *next.key.key));
            self.own = self.next.take();
        }
        let own = self.own.as_ref().expect("made above");
        if !around.in_room || !around.connected {
            return;
        }
        let left = (own.holders.keys())
            .filter_map(|d| self.left.get(d))
            .map(|t| t + LEFT_GRACE_MS)
            .min();
        let after_left = self.changed_for_left.map_or(0, |t| t + LEFT_EVERY_MS);
        let left = left.map(|t| t.max(after_left));
        let come: BTreeMap<PublicKey, u64> = (self.listeners.keys())
            .filter(|d| around.lets_in(d) && !own.holders.contains_key(d))
            .map(|d| {
                let member = around.allowed[d];
                let pace = self.comes.get(&member).copied().unwrap_or_default();
                (member, pace.next(COMES))
            })
            .collect();
        // Where nobody has its key nobody is bothered by another.
        let gathered = match own.holders.is_empty() {
            true => 0,
            false => self.changes.next(CHANGES),
        };
        let wanted = (come.values().min().copied().into_iter())
            .chain(left)
            .fold(own.made + own.lasts, u64::min)
            .max(gathered);
        if now < wanted {
            return due.at(wanted);
        }
        for (member, _) in come.into_iter().filter(|(_, at)| *at <= now) {
            self.comes.entry(member).or_default().take(COMES, now);
        }
        if left.is_some_and(|t| now >= t) {
            self.changed_for_left = Some(now);
        }
        let reached = (self.listeners.keys())
            .filter(|d| around.lets_in(d))
            .map(|d| (*d, around.allowed[d]))
            .collect();
        self.next = Some(self.new_key(reached, now));
        self.changes.take(CHANGES, now);
        due.at(now + SWITCH_LEAST_MS);
    }

    fn new_key(&mut self, holders: BTreeMap<PublicKey, PublicKey>, now: u64) -> Own {
        self.number += 1;
        Own {
            key: FrameKey::new(self.number),
            holders,
            made: now,
            lasts: RENEW_MS + random_below(RENEW_WITHIN_MS),
            leaves: false,
            given: None,
        }
    }

    /// The keys that `device` is to hold, where there are any.
    fn list_for(&self, device: &PublicKey) -> Option<KeyList> {
        let keys: Vec<FrameKey> = [&self.own, &self.next]
            .into_iter()
            .flatten()
            .filter(|own| own.holders.contains_key(device))
            .map(|own| own.key.clone())
            .collect();
        (!keys.is_empty()).then_some(KeyList {
            keys,
            void_below: self.void_below,
        })
    }

    /// Gathers what is still to be said, to everybody at once.
    fn say(&mut self, around: &Around, due: &mut Due) {
        if !around.connected || !around.in_room || !self.sending.is_empty() {
            return;
        }
        let now = around.now;
        let mut out: BTreeMap<PublicKey, pb::CallKeyMessage> = BTreeMap::new();
        for device in around
            .room
            .iter()
            .filter(|d| around.allowed.contains_key(d))
        {
            if out.len() == call_keys::REQUEST_MOST {
                // The others once this is taken.
                break;
            }
            if let Some(until) = self.held_back.get(device) {
                due.at(*until);
                continue;
            }
            let slower = self.slower(&around.allowed[device]);
            let mut message = pb::CallKeyMessage::default();
            if let Some(list) = self.list_for(device)
                && let Some(listener) = self.listeners.get_mut(device)
            {
                listener.say(&list, &mut message, (now, slower), due);
            }
            self.say_ask(device, &mut message, around, due);
            if message != pb::CallKeyMessage::default() {
                out.insert(*device, message);
            }
        }
        self.sending = out.keys().copied().collect();
        if let Some(next) = self.next.as_mut().filter(|_| !out.is_empty()) {
            next.leaves = true;
        }
        self.sent_at = now;
        self.sent_bytes = out.values().map(|m| m.encoded_len() as u64).sum();
        self.out = out;
    }

    /// How many asks are open, of one member's devices only so many.
    fn asks_open(&self) -> usize {
        let mut open: BTreeMap<PublicKey, u64> = BTreeMap::new();
        for heard in self.heard.values().filter(|h| h.open.is_some()) {
            *open.entry(heard.of).or_default() += 1;
        }
        open.values().map(|n| (*n).min(FULL_PACE) as usize).sum()
    }

    /// How many times as long each device of `member` waits to be told something
    /// again: all of them together cost no more than a few.
    fn slower(&self, member: &PublicKey) -> u64 {
        let devices = self.crowd.get(member).copied().unwrap_or_default();
        devices.div_ceil(FULL_PACE).max(1)
    }

    fn asks_many(&self) -> bool {
        self.asks_open() >= BUSY_WITH
    }

    /// Says what this device holds of `device`'s, and asks for what it lacks.
    fn say_ask(
        &mut self,
        device: &PublicKey,
        message: &mut pb::CallKeyMessage,
        around: &Around,
        due: &mut Due,
    ) {
        let now = around.now;
        let asked = self.asks_open() as u64;
        let many = self.asks_many();
        let slower = self.slower(&around.allowed[device]);
        let Some(heard) = self.heard.get_mut(device) else {
            return;
        };
        if std::mem::take(&mut heard.confirm) {
            let said = heard.hearing.as_ref().and_then(Hearing::confirms);
            message.confirmed.extend(said);
        }
        if (heard.open.as_ref()).is_some_and(|open| now >= open.made + ASK_SERVES_MS) {
            heard.open = None;
            heard.ask_at = now;
        }
        if heard.open.is_none() {
            if now < heard.ask_at {
                return due.at(heard.ask_at);
            }
            let giver = Party {
                identity: around.allowed[device],
                device: *device,
            };
            // By the clock, so that it rises from one stay to the next.
            heard.above = now.max(heard.above.saturating_add(1));
            let mine = (self.me, self.stay);
            let (number, head) = (heard.above, around.head);
            heard.open = Some(Open {
                asked: call_keys::ask(around.device, self.place, mine, giver, number, head),
                made: now,
                again: Again::default(),
            });
        }
        let open = heard.open.as_mut().expect("made above");
        let mut at = open.again.due(slower);
        if let Some(last) = open.again.last.filter(|_| many) {
            let all = asked * ANSWER_BYTES;
            let wait = (self.line).map_or(0, |(took, bytes)| all * took / bytes);
            let wait = wait.min(BUSY_MS);
            let busy = self.answered.max(last) + wait;
            at = at.max(busy.min(open.made + BUSY_MOST_MS));
        }
        if now < at {
            return due.at(at);
        }
        open.again.said(now);
        message.ask = Some(open.asked.signed.clone());
        due.at(open.again.due(slower));
    }

    fn drop_earlier(&mut self, now: u64, due: &mut Due) {
        for (device, heard) in &mut self.heard {
            let gone: Vec<u64> = (heard.keys.iter())
                .filter(|(_, (_, goes))| goes.is_some_and(|t| now >= t))
                .map(|(&number, _)| number)
                .collect();
            for number in &gone {
                heard.keys.remove(number);
                self.puts.push(put(*device, *number, random_bytes()));
            }
            // The live key goes in last, so that LiveKit's current slot names it.
            if let Some((number, (key, _))) = heard.keys.last_key_value()
                && !gone.is_empty()
            {
                self.puts.push(put(*device, *number, *key.key));
            }
            heard
                .keys
                .values()
                .filter_map(|(_, goes)| *goes)
                .for_each(|t| due.at(t));
        }
    }

    /// Notes who in the room can't hear whom, and says so once it has lasted.
    fn tell_people(&mut self, around: &Around, due: &mut Due) {
        if !around.in_room {
            // It sees nobody then.
            self.since.clear();
            self.told = None;
            return;
        }
        let now = around.now;
        self.since.retain(|d, _| around.room.contains(d));
        let sends = self.own.as_ref().map_or(0, |own| own.key.number);
        let mut people = vec![];
        for device in around.room {
            let shut_out = !around.allowed.contains_key(device);
            let listener = self.listeners.get(device);
            let hears = listener.is_some_and(|l| l.holds() >= Some(sends));
            let heard = self.heard.get(device);
            let heard = heard.is_some_and(|h| !h.keys.is_empty() && !h.blind);
            let since = self.since.entry(*device).or_default();
            let hears_it = shut_out || heard;
            if since.unheard.is_some() && hears_it {
                let from = *since.opens.get_or_insert(now);
                match now >= from + HEARD_AGAIN_MS {
                    true => (since.unheard, since.opens) = (None, None),
                    false => due.at(from + HEARD_AGAIN_MS),
                }
            } else {
                since.opens = None;
            }
            let unheard_from = since.unheard.filter(|_| hears_it);
            // A log that is being fetched may let it in, so nothing is said until it
            // is there. But anybody can have it fetched, so the time goes on.
            let known = around.current || since.shut_out.is_some();
            if shut_out && around.connected && !around.current {
                due.at(now + LOOK_AGAIN_MS);
            }
            let mut lasts = |since: &mut Option<u64>, is: bool| {
                let from = is.then(|| *since.get_or_insert(now));
                *since = from;
                from.is_some_and(|from| {
                    let at = from + UNHEARD_MS;
                    if now < at {
                        due.at(at);
                    }
                    now >= at
                })
            };
            people.push(Person {
                device: *device,
                identity: around.allowed.get(device).copied(),
                shut_out: lasts(&mut since.shut_out, shut_out && known) && around.current,
                unheard: lasts(&mut since.unheard, !hears_it),
                unhearing: lasts(&mut since.unhearing, !shut_out && !hears),
            });
            since.unheard = since.unheard.or(unheard_from);
        }
        if self.told.as_ref() != Some(&people) {
            self.told = Some(people.clone());
            self.people = Some(people);
        }
    }
}

impl Listener {
    /// The highest number of a key that it confirmed.
    fn holds(&self) -> Option<u64> {
        self.newest
            .holds
            .max(self.before.as_ref().and_then(|to| to.holds))
    }

    /// What it is still to be told so that it holds `list`, with waits `slower`
    /// times as long as usual.
    fn say(
        &mut self,
        list: &KeyList,
        message: &mut pb::CallKeyMessage,
        (now, slower): (u64, u64),
        due: &mut Due,
    ) {
        let numbers = list.keys.iter().map(|k| k.number).collect();
        let content: Content = (numbers, list.void_below);
        let setup = (self.newest.setup_at).map_or(0, |t| t + SETUP_AGAIN_MS * slower);
        let mut setup = if self.wants_setup { Some(setup) } else { None };
        if let Some(at) = setup
            && now < at
        {
            due.at(at);
            setup = None;
        }
        let with_setup = setup.is_some();
        for (is_newest, to) in [
            (true, Some(&mut self.newest)),
            (false, self.before.as_mut()),
        ] {
            let Some(to) = to else { continue };
            // A key no longer in the list goes by itself once a newer one came.
            let told = to.said.as_ref().is_some_and(|said| {
                let (keys, void_below) = &said.content;
                *void_below == content.1 && content.0.iter().all(|k| keys.contains(k))
            });
            if !told {
                let sealed = to.giving.seal(list);
                let newest = list.keys.last().map_or(0, |k| k.number);
                to.boxes.push_front((sealed.number, newest));
                to.boxes.truncate(BOXES_KNOWN);
                to.said = Some(Said {
                    content: content.clone(),
                    sealed,
                    confirmed: false,
                    again: Again::default(),
                });
            }
            let said = to.said.as_mut().expect("said above");
            let setup = is_newest && with_setup;
            if !setup && (said.confirmed || now < said.again.due(slower)) {
                if !said.confirmed {
                    due.at(said.again.due(slower));
                }
                continue;
            }
            said.again.said(now);
            if !said.confirmed {
                due.at(said.again.due(slower));
            }
            message.boxes.push(said.sealed.clone());
            if setup {
                to.setup_at = Some(now);
                message.setup = Some(to.giving.setup.clone());
            }
        }
        if with_setup {
            self.wants_setup = false;
        }
    }
}

fn put(device: PublicKey, number: u64, key: [u8; call_keys::KEY_BYTES]) -> Put {
    Put {
        device,
        slot: slot(number),
        key,
    }
}

/// The earliest of the times named to it.
struct Due(Option<u64>);

impl Due {
    fn at(&mut self, t: u64) {
        self.0 = Some(self.0.map_or(t, |before| before.min(t)));
    }
}

#[cfg(test)]
mod tests;
