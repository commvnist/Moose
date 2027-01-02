//! The app's engine, told things by a server.

use std::collections::BTreeMap;
use std::sync::Arc;

use moose_client::{
    Engine, Event as Told, Intent, Keys, Lasting, Sending, Source, Status, Wish, rich,
};
use moose_crypto::keys::{Purpose, SigningKey};
use moose_e2ee::encryption::{GroupMode, HeldKey};
use moose_e2ee::names;
use moose_e2ee::report;
use moose_identity::chain::AccountState;
use moose_log::community::ChannelKind;
use moose_proto::Message;
use moose_proto::v1::client_frame::Request;
use moose_proto::v1::community_entry::Change;
use moose_proto::v1::event::Event;
use moose_proto::v1::response::Result as Answer;
use moose_proto::v1::server_frame::Frame;
use moose_proto::v1::{self as pb};

use crate::chain;
use crate::group::older_key;
use crate::hub::{HOME, Hub, Side, World};
use crate::items::reported;
use crate::log::{COMMUNITY, GROUP, Log, PROVEN_CODE, ids, start};
use crate::messages::{envelope, signed};
use crate::patch::patched;
use crate::people::{self, JOINER, Person, people};
use crate::reach::{reached, variant};
use crate::records::Records;
use crate::seals::member_status;

/// Who the engine is, and what it knows at first, by an input's first byte.
/// It was away while others wrote and changed things, and signs in.
pub const MEMBER: u8 = 0;
/// In a conversation.
pub const TALKING: u8 = 1;
pub const JOINING: u8 = 2;
pub const FOUNDING: u8 = 3;
/// Members others added to their groups meanwhile.
pub const ADDED: u8 = 4;
pub const INVITED: u8 = 5;
const STARTS: u8 = 6;

/// What a record is; the rest of its tag says which request it answers, who
/// speaks, or how much later it comes.
///
/// An answer goes to the first request of its kind, else to the one named.
pub const ANSWER: u8 = 0;
pub const EVENT: u8 = 1;
/// A change to the log, as an event.
pub const CHANGE: u8 = 2;
/// A message sealed with the newest key others hold: by whom, and how
/// ([`LIVE`]) is in the tag.
pub const MESSAGE: u8 = 3;
pub const FRAME: u8 = 4;
pub const LATER: u8 = 5;
/// The connection drops and comes back.
pub const AGAIN: u8 = 6;
/// The person writes the bytes as a text.
pub const WRITE: u8 = 7;
/// The server answers all there is to answer.
pub const SETTLE: u8 = 8;
/// Its answer with the bytes' fields added, once the engine asks for what
/// they are part of; till then it gets true ones.
pub const WITH: u8 = 9;
/// Its answer with [`patched`] bytes.
pub const PATCH: u8 = 10;
/// Another member's app writes the bytes or makes the change they hold, or
/// the first member's knows of that change while the server hides it
/// ([`REFUSALS`]): the messages that member then sends say so.
pub const OTHER: u8 = 11;
/// The person joins a call, sees who is in it, leaves it.
pub const CALL: u8 = 12;
/// The first member's app reports the newest message, or a report holds the
/// bytes, about its sender or whom the tag names; the person looks at the
/// reports.
pub const REPORT: u8 = 13;
/// Who the tag names says something of themselves, the person in their app or
/// another member on the server; the rest of it says how.
pub const STATUS: u8 = 14;
/// The person reacts to the newest message or edits it, makes the change the
/// bytes hold, or writes them where a channel was opened against the rules
/// and sends them anyway.
pub const ACT: u8 = 15;
pub const KINDS: u8 = 16;
/// The server tells how an account goes on, by the steps the bytes hold,
/// which their holders sign. Whose it is is in the rest of the tag.
pub const STEPS: u8 = ACT + 8 * KINDS;
/// The person's own account goes on by such steps: the app hands them in.
pub const OWN: u8 = STEPS + 4 * KINDS;
/// The same, and only the server has them, which doesn't tell of it.
pub const UNTOLD: u8 = OWN + KINDS;

/// How the person sets their status, by its tag's choice / 4.
pub const CHOSEN: u8 = 0;
/// They appear offline.
pub const HIDDEN: u8 = 1;
/// Nobody used the device for a while, as their devices share.
pub const AUTOMATIC: u8 = 2;
/// What the app kept from before.
pub const KEPT: u8 = 3;

/// How a message record's content is sent, by its tag's choice / 4.
pub const LIVE: u8 = 0;
/// As a control message.
pub const CONTROL: u8 = 1;
/// Under the oldest key, stored for whoever asks for history.
pub const STORED: u8 = 2;
pub const PINS: u8 = 3;

/// What a server that hides a change says once it is given it, by the tag's
/// choice / 2 - 1.
pub const REFUSALS: [Option<pb::ErrorCode>; 6] = [
    None,
    Some(pb::ErrorCode::EntryRefused),
    Some(pb::ErrorCode::StaleHead),
    Some(pb::ErrorCode::Internal),
    // And from then on it gives nobody any entries.
    Some(pb::ErrorCode::EntryRefused),
    Some(pb::ErrorCode::RateLimited),
];

const CONVERSATION: u64 = 5;

fn keys(who: usize) -> Keys {
    let person = &people()[who];
    Keys {
        secrets: person.secrets.clone(),
        device: SigningKey::from_seed(&person.device.to_seed()),
        account: person.chain().clone(),
    }
}

/// A member's engine that knows the fixed log and nothing else.
fn holding(who: usize, which: u8) -> Vec<u8> {
    let me = keys(who);
    pb::ClientState {
        secrets: me.secrets.to_bytes().to_vec(),
        device_seed: me.device.to_seed().to_vec(),
        account: Some(me.account.to_proto(0)),
        log: start(which).entries.clone(),
        space: if which == COMMUNITY { 0 } else { CONVERSATION },
        shared_groups: which == COMMUNITY,
        ..Default::default()
    }
    .encode_to_vec()
}

fn restored(saved: &[u8]) -> Engine {
    Engine::restore(saved, HOME).expect("the state is whole")
}

/// A saved state without the names of the space's groups, as from releases to
/// 0.10.0 too where a device was in none: it asks the server for them.
fn unnamed(saved: &[u8]) -> Vec<u8> {
    let mut state = pb::ClientState::decode(saved).expect("the state is whole");
    (state.names_at, state.names) = (0, vec![]);
    state.encode_to_vec()
}

type HeldKeys = BTreeMap<u64, Vec<HeldKey>>;

/// A space three people talk in, as each run finds it. Its groups' keys are
/// random, so they differ in each process.
struct Kept {
    hub: Hub,
    now: u64,
    channel: u64,
    /// The second member's engine before any group was made, closed before the
    /// server told it the groups' names, and once it was in the groups; both
    /// missed the rest.
    fresh: Vec<u8>,
    whole: Vec<u8>,
    /// The first member's at the end.
    first: Vec<u8>,
    keys: HeldKeys,
}

/// Turns come one after another, a few seconds apart.
fn pass(world: &mut World) {
    for _ in 0..4 {
        world.settle(200);
        world.later(20_000);
    }
    world.settle(200);
}

impl Kept {
    fn new(which: u8) -> Self {
        let mode = if which == COMMUNITY {
            GroupMode::Shared
        } else {
            GroupMode::PerChannel
        };
        let hub = Hub::new(Some(start(which)), mode);
        let mut world = World {
            now: start(which).time * 1000,
            set: 0,
            hub,
            sides: vec![],
        };
        // Each publishes key packages before any makes a group.
        let mut saved = vec![];
        for who in [0, 1, 2] {
            let side = Side::new(who, restored(&holding(who, which)));
            world.sides = vec![side];
            world.connect(0);
            let groups = |r: &Request| matches!(r, Request::GetCommits(_));
            while let Some(at) = world.sides[0].asked.iter().position(|(_, r)| !groups(r)) {
                world.sides[0].asked.swap(0, at);
                world.answer_next(0);
            }
            saved.push(world.sides[0].engine.snapshot());
        }
        let channel = world.hub.channel(ChannelKind::Text);
        let side = |who: usize| Side::new(who, restored(&saved[who]));
        world.sides = vec![side(0), side(2)];
        world.connect(0);
        world.connect(1);
        pass(&mut world);
        write(&mut world, 0, channel, "one");
        write(&mut world, 1, channel, "two");
        world.sides.push(side(1));
        world.connect(2);
        pass(&mut world);
        write(&mut world, 2, channel, "three");
        pass(&mut world);
        let whole = world.sides.pop().expect("just added").engine.snapshot();
        assert!(!world.hub.messages.is_empty(), "nobody could write");
        // While it is away, which makes it a moderator.
        let roles = pb::SetMemberRoles {
            member: people()[1].id(),
            roles: vec![ids().managers, ids().helpers],
        };
        let now = world.now;
        if which == COMMUNITY {
            let made = world.sides[0].change(Change::SetMemberRoles(roles), now);
            assert!(made, "the owner gives roles");
            world.sides[0].hear_back();
        }
        write(&mut world, 0, channel, "four");
        let add = |name: &str| {
            Change::CreateChannel(pb::CreateChannel {
                name: name.into(),
                ..Default::default()
            })
        };
        let now = world.now;
        world.sides[0].change(add("more"), now);
        world.sides[0].hear_back();
        pass(&mut world);
        let removed = pb::Kick {
            member: people()[3].id(),
            ..Default::default()
        };
        let removed = Change::Kick(removed);
        world.sides[0].change(removed, now);
        world.sides[0].hear_back();
        pass(&mut world);
        write(&mut world, 1, channel, "five");
        pass(&mut world);
        Kept {
            now: world.now,
            channel,
            fresh: unnamed(&saved[1]),
            whole,
            first: world.sides[0].engine.snapshot(),
            keys: world.sides[0].engine.epoch_keys(),
            hub: world.hub,
        }
    }
}

fn write(world: &mut World, side: usize, channel: u64, text: &str) {
    let now = world.now;
    world.sides[side].engine.send_text(channel, text, now);
    world.sides[side].hear_back();
    world.settle(200);
}

fn kept<T>(which: u8, run: impl FnOnce(&Kept) -> T) -> T {
    thread_local! {
        static KEPT: [Kept; 2] = [Kept::new(COMMUNITY), Kept::new(GROUP)];
    }
    KEPT.with(|kept| run(&kept[usize::from(which != COMMUNITY)]))
}

struct Run {
    /// The engine under test is the first side.
    world: World,
    channel: u64,
    keys: HeldKeys,
    /// The first member's engine, until it is wanted.
    first: Vec<u8>,
    /// Whether the server gives messages the last time there is.
    far: bool,
    /// Whether it doesn't say which device sent them.
    unnamed: bool,
    /// The log as the first member knows it, with what the server hides.
    hidden: Option<Log>,
}

impl Run {
    fn new(which: u8) -> Self {
        let which = which % STARTS;
        let log = match which {
            TALKING | INVITED => GROUP,
            _ => COMMUNITY,
        };
        let new = |intent| Engine::new(keys(JOINER), HOME, intent).expect("the keys fit");
        kept(log, |kept| {
            let (who, mut engine) = match which {
                JOINING => {
                    let invite_code = PROVEN_CODE.to_vec();
                    (JOINER, new(Intent::Join { invite_code }))
                }
                FOUNDING => {
                    let intent = Intent::Found {
                        claim_token: "token".into(),
                        name: "New".into(),
                        invite_code: vec![1; 16],
                    };
                    (JOINER, new(intent))
                }
                ADDED | INVITED => (1, restored(&kept.fresh)),
                _ => (1, restored(&kept.whole)),
            };
            engine.use_statuses();
            let founding = which == FOUNDING;
            let side = Side::new(who, engine);
            let hub = if founding {
                Hub::new(None, GroupMode::Shared)
            } else {
                kept.hub.clone()
            };
            let mut told = Run {
                world: World {
                    hub,
                    sides: vec![side],
                    now: kept.now,
                    set: 0,
                },
                channel: kept.channel,
                keys: kept.keys.clone(),
                first: if founding { vec![] } else { kept.first.clone() },
                far: false,
                unnamed: false,
                hidden: None,
            };
            told.world.connect(0);
            told
        })
    }

    /// The first member's side, which comes online when it is first wanted.
    fn first(&mut self) -> Option<usize> {
        if self.world.sides.len() == 1 {
            if self.first.is_empty() {
                return None;
            }
            self.world.sides.push(Side::new(0, restored(&self.first)));
            self.world.connect(1);
            self.world.settle(40);
        }
        Some(1)
    }

    /// The request an answer goes to: the first of its kind, else the one at
    /// `choice`.
    fn asked(&mut self, answer: Option<&Answer>, choice: usize) -> Option<(u64, Request)> {
        let asked = &mut self.world.sides[0].asked;
        let same = answer.and_then(|a| asked.iter().position(|(_, r)| answers(r, a)));
        let at = same.unwrap_or(choice % asked.len().max(1));
        (at < asked.len()).then(|| asked.remove(at))
    }

    fn take(&mut self, tag: u8, bytes: &[u8]) {
        let choice = usize::from(tag / KINDS);
        match tag % KINDS {
            ANSWER => {
                if let Ok(answer) = pb::Response::decode(bytes)
                    && let Some((id, _)) = self.asked(answer.result.as_ref(), choice)
                {
                    let answer = pb::Response {
                        request_id: id,
                        ..answer
                    };
                    self.world.send(0, Frame::Response(answer));
                }
            }
            kind @ (WITH | PATCH) => {
                let part = pb::Response::decode(bytes).ok();
                let part = part.filter(|_| kind == WITH).and_then(|r| r.result);
                if let Some(part) = &part {
                    let waits = |run: &Self| {
                        let asked = &run.world.sides[0].asked;
                        asked.iter().any(|(_, request)| answers(request, part))
                    };
                    for _ in 0..60 {
                        if waits(self) || !self.world.answer_next(0) {
                            break;
                        }
                    }
                }
                if let Some((id, request)) = self.asked(part.as_ref(), choice) {
                    self.answer_changed(id, request, kind, bytes);
                }
            }
            EVENT => {
                if let Ok(mut event) = pb::Event::decode(bytes) {
                    if let Some(Event::Attestation(a)) = &mut event.event
                        && let (Some(who), Some(signed)) =
                            (people::person(&a.signer), &mut a.attestation)
                        && signed.signature.is_empty()
                    {
                        *signed = who.device.sign(Purpose::Attestation, signed.body.clone());
                    }
                    self.world.send(0, Frame::Event(event));
                }
            }
            CHANGE => {
                let log = self.world.hub.log.as_mut();
                if let Some(entry) = log.and_then(|log| log.next(choice as u8, bytes)) {
                    let time = self.world.hub.log.as_ref().map_or(0, |log| log.time);
                    self.world.now = self.world.now.max(time * 1000);
                    let said = self.world.hub.append(&entry, None);
                    self.world
                        .say(&said.unwrap_or_else(|_| vec![Event::EntryAppended(entry)]));
                }
            }
            MESSAGE => self.message(choice as u8, bytes),
            FRAME => self.world.receive(0, bytes),
            LATER => {
                let steps = [1, 50, 1_000, 20_000, 600_000, 90_000_000];
                let by = steps[choice % steps.len()];
                match choice / steps.len() {
                    0 => self.world.later(by),
                    1 => self.world.set_clock(by),
                    _ if choice % 2 == 0 => self.far = true,
                    _ => self.unnamed = true,
                }
            }
            AGAIN => {
                self.world.sides[0].engine.disconnected();
                self.world.connect(0);
            }
            WRITE => {
                let text = String::from_utf8_lossy(bytes);
                let now = self.world.now;
                let side = &mut self.world.sides[0];
                side.engine.send_text(self.channel, &text, now);
                side.hear_back();
            }
            SETTLE => self.world.settle(60),
            OTHER if choice > 1 && !choice.is_multiple_of(2) => self.hide(choice / 2 - 1, bytes),
            OTHER => {
                let now = self.world.now;
                let Some(first) = self.first() else { return };
                let side = &mut self.world.sides[first];
                if choice.is_multiple_of(2) {
                    side.engine
                        .send_text(self.channel, &String::from_utf8_lossy(bytes), now);
                } else if let Ok(entry) = pb::CommunityEntry::decode(bytes)
                    && let Some(change) = entry.change
                {
                    side.change(change, now);
                }
                self.world.sides[first].hear_back();
                while self.world.answer_next(first) {}
            }
            CALL => self.call(choice),
            STATUS => self.status(choice, bytes),
            ACT if choice >= 8 => self.steps(choice - 8, bytes),
            ACT => self.act(choice, bytes),
            _ => self.report(choice, bytes),
        }
    }

    /// The server hides the change the bytes hold, by the author and at the
    /// time they name.
    fn hide(&mut self, refusal: usize, bytes: &[u8]) {
        let Some(known) = &self.world.hub.log else {
            return;
        };
        let head = known.state.head_sequence;
        if self
            .hidden
            .as_ref()
            .is_none_or(|log| log.state.head_sequence <= head)
        {
            self.hidden = Some(known.clone());
        }
        let log = self.hidden.as_mut().expect("just made");
        let said = pb::CommunityEntry::decode(bytes).unwrap_or_default();
        let who = people().iter().position(|p| p.id() == said.author);
        // Short of where milliseconds would overflow here.
        log.time = log.time.max(said.created_at.min(1 << 50));
        let Some(entry) = log.next(who.unwrap_or(0) as u8, bytes) else {
            return;
        };
        if log.state.apply(&entry).is_err() {
            return;
        }
        log.entries.push(entry);
        let refusal = refusal % REFUSALS.len();
        self.world.hub.refuses = REFUSALS[refusal];
        self.world.hub.fails = refusal == 4;
    }

    /// What the first member's app sends, naming the newest entry it knows
    /// of. A delivered entry of one byte stands for the one that many places
    /// after the server's newest.
    fn knowing(&self, bytes: &[u8]) -> Option<Vec<u8>> {
        let log = self.hidden.as_ref()?;
        let head = self.world.hub.log.as_ref()?.entries.len();
        let mut all = pb::Sealed::decode(bytes).ok()?;
        let body = all.body.as_mut()?;
        let mut inner = pb::SealedBody::decode(body.body.as_slice()).ok()?;
        if inner.gossip.is_none() {
            inner.gossip = log.entries.last().cloned();
        }
        if let Some(pb::content::Kind::EntriesDelivery(brought)) =
            inner.content.as_mut().and_then(|c| c.kind.as_mut())
        {
            for entry in &mut brought.entries {
                if let [n] = entry.body[..]
                    && let Some(known) = log.entries.get(head + usize::from(n))
                {
                    *entry = known.clone();
                }
            }
        }
        body.body = inner.encode_to_vec();
        Some(all.encode_to_vec())
    }

    /// The hub's own answer, changed on its way.
    fn answer_changed(&mut self, id: u64, request: Request, how: u8, bytes: &[u8]) {
        let (answer, events) = self.world.ask(0, request);
        if !bytes.is_empty() {
            reached(format!("changed {}", variant(&answer)));
        }
        let answer = pb::Response {
            request_id: id,
            result: Some(answer),
        }
        .encode_to_vec();
        let changed = if how == WITH {
            [&answer, bytes].concat()
        } else {
            patched(&answer, bytes)
        };
        if let Ok(mut changed) = pb::Response::decode(changed.as_slice()) {
            changed.request_id = id;
            self.world.send(0, Frame::Response(changed));
        }
        self.world.say(&events);
    }

    fn message(&mut self, choice: u8, bytes: &[u8]) {
        let who = &people()[usize::from(choice % 4)];
        let how = choice / 4;
        let knowing = choice
            .is_multiple_of(4)
            .then(|| self.knowing(bytes))
            .flatten();
        let bytes = knowing.as_deref().unwrap_or(bytes);
        let own = self.world.sides[0].engine.epoch_keys();
        let keys = [&own, &self.keys].map(|k| k.get(&self.channel));
        let mut keys: Vec<&HeldKey> = keys.into_iter().flatten().flatten().collect();
        keys.sort_by_key(|key| key.epoch);
        let key = if how == STORED {
            keys.first()
        } else {
            keys.last()
        };
        let (epoch, key) = key.map_or((2, older_key(2)), |held| (held.epoch, held.key));
        let place = (self.channel, epoch);
        self.world.hub.store(pb::StoredMessage {
            channel: place.0,
            sender_device: if self.unnamed {
                vec![]
            } else {
                who.device.public().to_vec()
            },
            epoch,
            envelope: envelope(place, &key, &signed(who, place, &key, bytes)),
            server_time: if self.far {
                moose_proto::MAX_NUMBER
            } else {
                self.world.now / 1000
            },
            control: how == CONTROL,
            pins: how == PINS,
            ..Default::default()
        });
        if how != STORED
            && let Some(message) = self.world.hub.messages.last().cloned()
        {
            self.world.say(&[Event::Message(message)]);
        }
    }

    fn report(&mut self, choice: usize, bytes: &[u8]) {
        let now = self.world.now;
        let stored = self.world.hub.messages.iter();
        let newest = stored.rev().find(|m| !m.control && !m.pins);
        let newest = newest.cloned().unwrap_or_default();
        if bytes.is_empty() {
            let Some(first) = self.first() else { return };
            let engine = &mut self.world.sides[first].engine;
            engine.report(
                newest.channel,
                newest.id,
                pb::ReportReason::Spam,
                "again",
                now,
            );
            self.world.sides[first].hear_back();
            while self.world.answer_next(first) {}
        } else {
            let me = &people()[self.world.sides[0].who].device;
            let (_, to) = report::verify_report_key(&report::report_key(me)).expect("its own key");
            let sent = |p: &&Person| p.device.public().to_vec() == newest.sender_device;
            let author = people().iter().find(sent);
            let author = author
                .filter(|_| choice.is_multiple_of(2))
                .unwrap_or(&people()[choice / 2 % 4]);
            let place = (newest.channel, newest.id, newest.epoch);
            let (body, sealed) = reported(author, place, &to, bytes);
            let to = me.public().to_vec();
            let hub = &mut self.world.hub;
            let of = (newest.channel, newest.id);
            hub.report(to, of, (body, sealed), now / 1000);
        }
        self.world.sides[0].engine.fetch_reports(true);
        self.world.sides[0].hear_back();
    }

    fn status(&mut self, choice: usize, bytes: &[u8]) {
        let (who, how) = (choice % 4, choice as u8 / 4);
        let now = self.world.now;
        let side = &mut self.world.sides[0];
        if who == side.who {
            let said = pb::MemberStatus::decode(bytes).unwrap_or_default();
            let status = Status {
                changed_at: said.changed_at,
                raised: said.raised,
                state: said.state(),
                state_until: said.state_until,
                emoji: said.emoji,
                text: said.text,
                text_until: said.text_until,
                own_text: said.own_text,
            };
            let wish = Wish {
                status: (!bytes.is_empty()).then_some(status),
                hidden: how == HIDDEN,
                automatic: how == AUTOMATIC,
            };
            // The app checks that first.
            if wish.status.as_ref().is_some_and(|s| !s.fits()) {
                return;
            }
            side.engine.set_idle(how == AUTOMATIC, now);
            let from = match how {
                AUTOMATIC => Source::Read,
                KEPT => Source::Kept,
                _ => Source::Chosen,
            };
            side.engine.set_status(wish, from, now);
            side.hear_back();
        } else if let (Some(log), Some(key)) =
            (side.engine.community(), side.engine.newest_names_key_held())
        {
            let who = &people()[who];
            let sealed = if bytes.is_empty() {
                vec![]
            } else {
                member_status(log, &key, who, bytes)
            };
            let said = self.world.hub.say_status(who, sealed);
            self.world.say(&[said]);
        }
    }

    fn steps(&mut self, choice: usize, bytes: &[u8]) {
        let world = &mut self.world;
        let own = choice >= 4;
        let who = &people()[if own { world.sides[0].who } else { choice }];
        let Ok(mut given) = pb::Account::decode(bytes) else {
            return;
        };
        if given.account.is_empty() {
            given.account = who.id();
        }
        if choice == 4 {
            let engine = &mut world.sides[0].engine;
            people::steps(&mut given.steps, Some(engine.account()));
            let took = engine.take_account(&given, world.now);
            reached(format!("took {}", variant(&took)));
            world.sides[0].hear_back();
            return;
        }
        people::steps(&mut given.steps, Some(world.hub.chain(who)));
        world.hub.take_steps(&given);
        if !own {
            world.say(&[Event::AccountSteps(given)]);
        }
    }

    /// Everybody's chain as the engine knows it.
    fn accounts(&self) -> Vec<Option<Arc<AccountState>>> {
        let engine = &self.world.sides[0].engine;
        let all = people().iter();
        all.map(|who| engine.account_of(&who.public()).cloned())
            .collect()
    }

    fn act(&mut self, choice: usize, bytes: &[u8]) {
        let now = self.world.now;
        let side = &mut self.world.sides[0];
        if choice > 2 {
            let community = side.engine.community();
            let channels = community.iter().flat_map(|c| c.channels.keys());
            let opened = channels.filter_map(|&c| Some((c, side.engine.opening(c)?.mark())));
            for (channel, mark) in opened.collect::<Vec<_>>() {
                reached("opened against the rules");
                let text = String::from_utf8_lossy(bytes);
                side.engine.send_text(channel, &text, now);
                side.engine.send_anyway(channel, mark, now);
            }
        } else if choice > 1 {
            let entry = pb::CommunityEntry::decode(bytes).unwrap_or_default();
            if let Some(change) = entry.change {
                side.change(change, now);
            }
        } else if let Some(newest) = side.told.iter().rev().find_map(|told| match told {
            Told::Message(m) if m.kind == rich::Kind::Text => Some(m),
            _ => None,
        }) {
            let body = String::from_utf8_lossy(bytes).into_owned();
            let (target, target_ref) = (newest.id, newest.reference.to_vec());
            let kind = if choice == 0 {
                pb::content::Kind::Reaction(pb::Reaction {
                    target,
                    target_ref,
                    emoji: body,
                    ..Default::default()
                })
            } else {
                pb::content::Kind::Edit(pb::Edit {
                    target,
                    target_ref,
                    body,
                    ..Default::default()
                })
            };
            let mut sending = Sending::new(pb::Content { kind: Some(kind) });
            // As the app does.
            sending.lasting = Some(Lasting {
                after: newest.disappears_after,
                since: newest.server_time,
            });
            let channel = newest.channel;
            side.engine.send(channel, sending, now);
        }
        side.hear_back();
    }

    fn call(&mut self, choice: usize) {
        let kind = if self.world.sides[0].engine.space() != 0 {
            ChannelKind::Text
        } else {
            ChannelKind::Voice
        };
        let channel = self.world.hub.channel(kind);
        let now = self.world.now;
        let first = if choice.is_multiple_of(4) {
            self.first()
        } else {
            None
        };
        let devices = [0, 1].map(|n: usize| people()[n].device.public());
        for side in [Some(0), first].into_iter().flatten() {
            let engine = &mut self.world.sides[side].engine;
            match choice % 4 {
                0 | 1 => engine.join_call(channel, now),
                2 => engine.call_room(channel, &devices, now),
                _ => engine.leave_call(channel, now),
            }
            self.world.sides[side].hear_back();
        }
    }
}

/// Whether `answer` is of the kind `request` asks for.
fn answers(request: &Request, answer: &Answer) -> bool {
    if let Answer::Ok(_) = answer {
        return matches!(
            request,
            Request::PublishKeyPackages(_)
                | Request::Attest(_)
                | Request::SetReportKey(_)
                | Request::WakeTags(_)
                | Request::SetIdle(_)
        );
    }
    matches!(
        (request, answer),
        (Request::Auth(_) | Request::OpenSpace(_), Answer::Ready(_))
            | (
                Request::GetSteps(_) | Request::GiveSteps(_),
                Answer::Account(_)
            )
            | (Request::GetHead(_), Answer::Head(_))
            | (Request::SetTags(_), Answer::TagsSet(_))
            | (Request::GetEntries(_), Answer::Entries(_))
            | (Request::SubmitEntry(_), Answer::EntryAccepted(_))
            | (Request::ClaimKeyPackage(_), Answer::KeyPackage(_))
            | (Request::SubmitCommit(_), Answer::CommitAccepted(_))
            | (Request::GetCommits(_), Answer::Commits(_))
            | (Request::GetWelcome(_), Answer::Welcome(_))
            | (Request::ClaimCommit(_), Answer::CommitLease(_))
            | (Request::SendCallKeys(_), Answer::CallKeysSent(_))
            | (Request::GetSegments(_), Answer::Segments(_))
            | (Request::GetGroups(_), Answer::Groups(_))
            | (Request::SendMessage(_), Answer::MessageAccepted(_))
            | (Request::GetHistory(_), Answer::Messages(_))
            | (Request::GetKeyLinks(_), Answer::KeyLinks(_))
            | (Request::PutKeyLinks(_), Answer::KeyLinksPut(_))
            | (Request::GetAttestations(_), Answer::Attestations(_))
            | (Request::GetPresence(_), Answer::Online(_))
            | (Request::GetVoice(_), Answer::Voice(_))
            | (Request::JoinVoice(_), Answer::VoiceToken(_))
            | (Request::GetReports(_), Answer::Reports(_))
            | (Request::GetReportKeys(_), Answer::ReportKeys(_))
            | (Request::GetProfiles(_), Answer::Profiles(_))
            | (Request::GetSendTokens(_), Answer::SendTokens(_))
            | (Request::CreateUpload(_), Answer::UploadReady(_))
            | (Request::SetStatus(_), Answer::StatusKept(_))
            | (Request::GetStatuses(_), Answer::Statuses(_))
    )
}

/// Hands `load` what a member's app saved, by `which`: in a community or a
/// conversation, in its groups or before it was in any. The engine it gives
/// goes on with a server and saves again.
pub fn settled_by(which: u8, load: impl FnOnce(&[u8]) -> Option<Engine>) {
    let log = if which & 1 == 0 { COMMUNITY } else { GROUP };
    kept(log, |kept| {
        let whole = if which & 2 == 0 {
            &kept.whole
        } else {
            &kept.fresh
        };
        let Some(engine) = load(whole) else { return };
        let mut world = World {
            hub: kept.hub.clone(),
            sides: vec![Side::new(1, engine)],
            now: kept.now,
            set: 0,
        };
        world.connect(0);
        for _ in 0..3 {
            world.settle(60);
            world.later(20_000);
        }
        let now = world.now;
        let engine = &mut world.sides[0].engine;
        if engine.is_member() {
            reached("a member");
        }
        let texts = |e: &Engine| e.queued().len();
        let mut again =
            Engine::restore(&engine.snapshot(), HOME).expect("what was saved is restored");
        assert_eq!(texts(engine), texts(&again), "a text is lost");
        settles(engine, now);
        settles(&mut again, now);
    });
}

pub fn engine(data: &[u8]) {
    let Some((&which, rest)) = data.split_first() else {
        return;
    };
    let mut told = Run::new(which);
    let mut before = told.accounts();
    for (tag, bytes) in Records(rest).take(40) {
        told.take(tag, bytes);
        let after = told.accounts();
        for (was, is) in before.iter().zip(&after) {
            if let (Some(was), Some(is)) = (was, is)
                && was.head() != is.head()
            {
                reached("an account moved");
                chain::moved(was, is);
            }
        }
        before = after;
    }
    let now = told.world.now;
    let side = &mut told.world.sides[0];
    for event in &side.told {
        reached(format!("told {}", variant(event)));
        if let Told::Notice(notice) = event {
            reached(format!("told of {}", variant(notice)));
        }
        if let Told::Reports(reports) = event
            && reports.iter().any(|r| r.reported.is_some())
        {
            reached("report shown");
        }
        if let Told::Message(message) = event
            && message.disappears_after != 0
        {
            reached("told a message that goes");
        }
        if let Told::Message(message) = event
            && message.server_time == moose_proto::MAX_NUMBER
        {
            reached("told a message of a far-off clock");
        }
    }
    if side.engine.door().is_some() {
        reached("door");
    }
    let shown = |who: &Person| side.engine.status_of(&who.public());
    for (n, who) in people().iter().enumerate() {
        if shown(who).is_some() {
            reached(if n == side.who {
                "own status"
            } else {
                "status"
            });
        }
    }
    let saved = side.engine.snapshot();
    let state = pb::ClientState::decode(saved.as_slice()).expect("it saves its state");
    if state.names_key_telling.is_some() {
        reached("a names key to tell");
    }
    let told = |id: &Vec<u8>| Some(names::check_of(id.as_slice().try_into().ok()?));
    let told: Vec<_> = state.names_key_told.iter().filter_map(told).collect();
    let named = side.engine.community().map(|c| &c.names_steps);
    for (key, step) in named.into_iter().flatten() {
        if told.contains(key) {
            let own = step.by == people()[side.who].public();
            reached(if own {
                "its names key told"
            } else {
                "a names key told"
            });
        }
    }
    let mut again = Engine::restore(&saved, HOME).expect("what was saved is restored");
    // Entries after one whose groups the server names wait to be sent again.
    assert!(side.engine.log().starts_with(again.log()), "another log");
    let heads = [&side.engine, &again].map(|engine| *engine.account().head());
    assert_eq!(heads[0], heads[1], "its account isn't kept");
    for engine in [&mut side.engine, &mut again] {
        settles(engine, now);
    }
}

/// The app calls `tick` when `next_wakeup` says: were a time that has come
/// never dealt with, it would without end.
fn settles(engine: &mut Engine, now: u64) {
    for _ in 0..100 {
        match engine.next_wakeup() {
            Some(at) if at <= now => engine.tick(now),
            _ => return,
        }
        engine.take();
    }
    panic!("a wake-up stays in the past");
}
