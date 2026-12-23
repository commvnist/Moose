//! The app's engine, told things by a server.

use std::collections::VecDeque;

use moose_client::{Engine, Intent, Keys};
use moose_core::encryption::HeldKey;
use moose_core::keys::{Purpose, SigningKey};
use moose_proto::Message;
use moose_proto::v1::client_frame::Request;
use moose_proto::v1::event::Event;
use moose_proto::v1::server_frame::Frame;
use moose_proto::v1::{self as pb};

use crate::group::older_key;
use crate::log::{COMMUNITY, GROUP, Log, ids, start};
use crate::messages::{envelope, signed};
use crate::people::{self, JOINER, PEOPLE, people};
use crate::records::Records;

/// Who the engine is, and what it knows at first, by an input's first byte.
pub const MEMBER: u8 = 0;
/// In a conversation, its hub reached itself and through the home.
pub const TALKING: u8 = 1;
pub const RELAYED: u8 = 2;
pub const JOINING: u8 = 3;
pub const FOUNDING: u8 = 4;
const STARTS: u8 = 5;

/// What a record is; the rest of its tag says which request it answers, who
/// speaks, or how much later it comes.
pub const ANSWER: u8 = 0;
pub const EVENT: u8 = 1;
/// A change to the log, as an event.
pub const CHANGE: u8 = 2;
/// A message in a channel whose keys the engine holds.
pub const MESSAGE: u8 = 3;
pub const FRAME: u8 = 4;
pub const LATER: u8 = 5;
/// The connection drops and comes back.
pub const AGAIN: u8 = 6;
/// The person writes the bytes as a text.
pub const WRITE: u8 = 7;
pub const KINDS: u8 = 8;

const HOME: &str = "home.example";
const CONVERSATION: u64 = 5;
/// The replica's id at the home, for a relayed conversation.
const REPLICA: u64 = 9;

struct Told {
    engine: Engine,
    log: Log,
    channel: u64,
    now: u64,
    /// The requests not answered yet, oldest first.
    asked: VecDeque<u64>,
    messages: u64,
}

fn keys(who: usize) -> Keys {
    let person = &people()[who];
    Keys {
        identity: SigningKey::from_seed(&person.key.to_seed()),
        device: SigningKey::from_seed(&person.device.to_seed()),
        document: person.signed_document(1),
        certificate: person.certificate(),
    }
}

fn holding(which: u8, space: u64) -> Engine {
    let me = keys(1);
    let state = pb::ClientState {
        identity_seed: me.identity.to_seed().to_vec(),
        device_seed: me.device.to_seed().to_vec(),
        document: Some(me.document),
        certificate: Some(me.certificate),
        log: start(which).entries.clone(),
        space,
        shared_groups: which == COMMUNITY,
        ..Default::default()
    };
    Engine::restore(&state.encode_to_vec(), HOME).expect("the state is whole")
}

impl Told {
    fn new(which: u8) -> Self {
        let kept = |engine, log| (engine, start(log).clone());
        let empty = |intent| Engine::new(keys(JOINER), HOME, intent).expect("the keys fit");
        let (mut engine, log) = match which % STARTS {
            MEMBER => kept(holding(COMMUNITY, 0), COMMUNITY),
            TALKING => kept(holding(GROUP, CONVERSATION), GROUP),
            RELAYED => {
                let mut engine = holding(GROUP, CONVERSATION);
                engine
                    .relay_through("replica.example", REPLICA)
                    .expect("a conversation can be relayed");
                kept(engine, GROUP)
            }
            JOINING => kept(
                empty(Intent::Join {
                    invite_code: crate::log::PROVEN_CODE.to_vec(),
                }),
                COMMUNITY,
            ),
            _ => kept(
                empty(Intent::Found {
                    claim_token: "token".into(),
                    name: "New".into(),
                    invite_code: vec![1; 16],
                }),
                COMMUNITY,
            ),
        };
        let channel = match which % STARTS {
            // A conversation has the one.
            TALKING | RELAYED => *log.state.channels.keys().next().expect("a channel"),
            _ => ids().general,
        };
        let held = (1..4).map(|epoch| HeldKey::confirmed(epoch, older_key(epoch)));
        engine.inherit_keys([(channel, held.collect())].into());
        let mut told = Told {
            engine,
            now: log.time * 1000,
            log,
            channel,
            asked: VecDeque::new(),
            messages: 0,
        };
        told.connect();
        told
    }

    fn connect(&mut self) {
        self.asked.clear();
        if self.engine.space() == 0 {
            self.send(Frame::Challenge(pb::Challenge {
                nonce: vec![1; 32],
                server_name: HOME.into(),
            }));
        } else {
            self.engine.open_space(self.now);
            self.hear_back();
        }
    }

    /// Has the engine take `frame`, from its hub.
    fn send(&mut self, frame: Frame) {
        let mut frame = pb::ServerFrame {
            space: self.engine.space(),
            frame: Some(frame),
        };
        if self.engine.is_relayed() {
            frame.space = CONVERSATION;
            frame = pb::ServerFrame {
                space: self.engine.space(),
                frame: Some(Frame::FromHub(frame.encode_to_vec())),
            };
        }
        self.receive(&frame.encode_to_vec());
    }

    fn receive(&mut self, frame: &[u8]) {
        if self.engine.receive(frame, self.now).is_err() {
            // What the app does then.
            self.engine.disconnected();
            self.connect_once_more();
        }
        self.hear_back();
    }

    fn connect_once_more(&mut self) {
        self.asked.clear();
        self.engine.open_space(self.now);
    }

    /// Notes what the engine asked.
    fn hear_back(&mut self) {
        let (frames, _) = self.engine.take();
        for frame in frames {
            let mut frame =
                pb::ClientFrame::decode(frame.as_slice()).expect("the engine sends frames");
            if let Some(Request::ToHub(pb::ToHub {
                request: Some(signed),
                ..
            })) = &frame.request
            {
                let asked = pb::HubRequest::decode(signed.body.as_slice());
                let Some(inner) = asked.ok().and_then(|r| r.frame) else {
                    continue;
                };
                frame = inner;
            }
            self.asked.push_back(frame.request_id);
        }
    }

    fn take(&mut self, tag: u8, bytes: &[u8]) {
        let choice = usize::from(tag / KINDS);
        match tag % KINDS {
            ANSWER => {
                if let Ok(mut answer) = pb::Response::decode(bytes)
                    && let Some(id) = self.asked.remove(choice % self.asked.len().max(1))
                {
                    answer.request_id = id;
                    self.send(Frame::Response(answer));
                }
            }
            EVENT => {
                if let Ok(mut event) = pb::Event::decode(bytes) {
                    if let Some(Event::Attestation(a)) = &mut event.event
                        && let (Some(who), Some(signed)) =
                            (people::person(&a.signer), &mut a.attestation)
                        && signed.signature.is_empty()
                    {
                        *signed = who.key.sign(Purpose::Attestation, signed.body.clone());
                    }
                    self.send(Frame::Event(event));
                }
            }
            CHANGE => {
                if let Some(entry) = self.log.next(choice as u8, bytes) {
                    if self.log.state.apply(&entry).is_ok() {
                        self.log.entries.push(entry.clone());
                    }
                    self.now = self.now.max(self.log.time * 1000);
                    self.event(Event::EntryAppended(entry));
                }
            }
            MESSAGE => {
                let who = &people()[choice % PEOPLE];
                let place = (self.channel, 2);
                let key = older_key(place.1);
                self.messages += 1;
                let message = pb::StoredMessage {
                    id: self.messages,
                    channel: place.0,
                    sender_device: who.device.public().to_vec(),
                    epoch: place.1,
                    envelope: envelope(place, &key, &signed(who, place, &key, bytes)),
                    server_time: self.now / 1000,
                    ..Default::default()
                };
                self.event(Event::Message(message));
            }
            FRAME => self.receive(bytes),
            LATER => {
                let steps = [1, 50, 1_000, 20_000, 600_000, 90_000_000];
                self.now += steps[choice % steps.len()];
                self.engine.tick(self.now);
                self.hear_back();
            }
            AGAIN => {
                self.engine.disconnected();
                self.connect();
            }
            _ => {
                let text = String::from_utf8_lossy(bytes);
                self.engine.send_text(self.channel, &text, self.now);
                self.hear_back();
            }
        }
    }

    fn event(&mut self, event: Event) {
        self.send(Frame::Event(pb::Event { event: Some(event) }));
    }
}

pub fn engine(data: &[u8]) {
    let Some((&which, rest)) = data.split_first() else {
        return;
    };
    let mut told = Told::new(which);
    for (tag, bytes) in Records(rest).take(12) {
        told.take(tag, bytes);
    }
    let saved = told.engine.snapshot();
    let mut again = Engine::restore(&saved, HOME).expect("what was saved is restored");
    // Entries after one whose groups the server names wait to be sent again.
    assert!(told.engine.log().starts_with(again.log()), "another log");
    for engine in [&mut told.engine, &mut again] {
        settles(engine, told.now);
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
