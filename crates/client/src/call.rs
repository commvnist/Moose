//! The calls this device is in.
//!
//! Each device in a call makes its own frame key and gives it to each device
//! that may hear it ([`keys`], docs/design/0014-call-keys.md). The app tells
//! the engine who LiveKit lists in the room ([`Engine::call_room`]) and whose
//! frames don't open ([`Engine::call_blind`]), and puts the keys the engine
//! gives it ([`Event::CallKeys`]) into LiveKit's keyring. No key of a call is
//! ever in saved state.
//!
//! A call may be held on another server's LiveKit (the one the first
//! device to join named): the server then answers with a ticket, which the
//! engine signs over to present there ([`Event::CallTicket`]), and since
//! that LiveKit tells this server nothing, the device says itself that it
//! is in the call, every [`PRESENCE_EVERY_MS`] while LiveKit lists it.

use super::*;
use host::CallHost;
use keys::{Around, CallKeys};
use moose_core::call_keys::{Party, Place as CallPlace};

mod host;
pub(crate) mod keys;
mod replies;

/// Why this device left its calls when the log no longer listed it.
const UNLISTED: &str = "Your account stopped listing this device, so it left the call. If it still belongs to you, join again in a moment.";
/// How often a device in a call held on another server says it is there
/// (the server forgets one silent for 150 seconds).
pub const PRESENCE_EVERY_MS: u64 = 60_000;
/// While somebody's grace runs, the engine looks at the time this often: where
/// it couldn't for as long as [`SLEPT_MS`], the device slept.
const LOOK_MS: u64 = 2_000;
const SLEPT_MS: u64 = 5_000;
/// How long who may be in a call stays as last read from the log: rights can end
/// by the clock alone.
const ALLOWED_MS: u64 = 1_000;
/// How long before keys are sent again that the server didn't take.
const REFUSED_MS: u64 = 1_000;

/// One call this device is in.
#[derive(Default)]
struct Call {
    /// Its keys, once this device has the community's log.
    keys: Option<CallKeys>,
    /// Devices LiveKit lists in the room, as the app last said, this one
    /// left out.
    room: BTreeSet<PublicKey>,
    /// LiveKit lists this device in the room.
    in_room: bool,
    /// Who may be in it, and when (ms) that was read; None once the log moved.
    allowed: Option<(BTreeMap<PublicKey, PublicKey>, u64)>,
    /// The server the call is wished at, while this device's way in is still
    /// asked for: asked again on the next connection.
    asked: Option<String>,
    /// The server the call is held on, when not this one.
    held_on: Option<String>,
    /// When (ms) this device last said it is in the call held elsewhere;
    /// None while it isn't in LiveKit's room there.
    present_at: Option<u64>,
}

/// Call-specific state associated with an Engine request.
#[derive(Debug)]
pub(super) enum PendingCall {
    Token {
        channel: Id,
    },
    Presence,
    Keys {
        channel: Id,
    },
    /// A key request whose call ended. Keep its transport slot and payload.
    Gone,
}

pub(super) enum CallReply {
    Token {
        channel: Id,
        token: pb::VoiceToken,
    },
    Ticket {
        channel: Id,
        via: String,
        ticket: Signed,
    },
    Keys {
        channel: Id,
        sent: pb::CallKeysSent,
    },
    JoinRefused {
        channel: Id,
        error: pb::Error,
    },
    KeysRefused {
        channel: Id,
        error: pb::Error,
    },
}

/// The calls this device is in, and who the server says is in each
/// channel's. A restored engine starts with none.
#[derive(Default)]
pub(super) struct Calls {
    calls: BTreeMap<Id, Call>,
    /// Who LiveKit lists in each channel's call, as the server last said:
    /// (identity, device) pairs.
    pub(crate) voice: BTreeMap<Id, Vec<(PublicKey, PublicKey)>>,
    /// When (Unix ms) each call in `voice` was seen to start: only a call
    /// an event showed beginning on a connection whose calls were already
    /// known, so one found on connecting is never taken as new.
    pub(crate) call_started: BTreeMap<Id, u64>,
    /// The server answered `GetVoice` on this connection.
    voice_known: bool,
}

impl Calls {
    /// `live`: an event, rather than the answer listing every call.
    pub(crate) fn voice_changed(&mut self, v: pb::VoiceChanged, live: bool, clock_ms: u64) {
        let participants: Vec<_> = v
            .participants
            .iter()
            .filter_map(|p| {
                Some((
                    PublicKey::from_bytes(&p.identity).ok()?,
                    PublicKey::from_bytes(&p.device).ok()?,
                ))
            })
            .collect();
        if participants.is_empty() {
            self.voice.remove(&v.channel);
            self.call_started.remove(&v.channel);
        } else {
            if live && self.voice_known && !self.voice.contains_key(&v.channel) {
                self.call_started.insert(v.channel, clock_ms);
            }
            self.voice.insert(v.channel, participants);
        }
    }

    /// Every call, as the server lists them.
    pub(crate) fn voice_listed(&mut self, rooms: Vec<pb::VoiceChanged>, clock_ms: u64) {
        // As for presence: events before the answer are in it.
        self.voice.clear();
        // A call that went on while away keeps its start; one that ended is
        // forgotten, and one begun meanwhile isn't dated.
        let mut started = std::mem::take(&mut self.call_started);
        for room in rooms {
            self.voice_changed(room, false, clock_ms);
        }
        started.retain(|channel, _| self.voice.contains_key(channel));
        self.call_started = started;
        self.voice_known = true;
    }

    /// Who is in which call is asked for anew on the next connection.
    pub(crate) fn voice_disconnected(&mut self) {
        self.voice.clear();
        self.voice_known = false;
    }

    /// The time went on by `step` (ms) since the engine last looked at it.
    fn calls_slept(&mut self, step: u64, now: u64) {
        if step >= SLEPT_MS {
            let keys = self.calls.values_mut().filter_map(|c| c.keys.as_mut());
            keys.for_each(|keys| keys.slept(now));
        }
    }

    fn join_call(&mut self, host: &mut CallHost<'_>, channel: Id, via: &str) {
        // Joined again, it comes in anew: the app holds none of the keys that
        // it was given before.
        host.invalidate_keys(channel);
        let asked = Some(via.into());
        let call = Call {
            asked,
            ..Call::default()
        };
        self.calls.insert(channel, call);
        // Else [`Engine::sync_calls`] does it once it is signed in.
        if host.signed_in() {
            self.ask_into_call(host, channel);
        }
        self.step_call(host, channel);
    }

    fn ask_into_call(&mut self, host: &mut CallHost<'_>, channel: Id) {
        let asked = self.calls.get(&channel).and_then(|c| c.asked.clone());
        if host.has_token_request(channel) {
            return;
        }
        let Some(via) = asked else { return };
        host.request(
            PendingCall::Token { channel },
            Request::JoinVoice(pb::JoinVoice { channel, via }),
        );
    }

    /// The devices LiveKit lists in `channel`'s room now (this device's
    /// own included or not), as the app reads them from LiveKit.
    fn call_room(&mut self, host: &mut CallHost<'_>, channel: Id, devices: &[PublicKey]) -> bool {
        let me = host.device_key();
        let Some(call) = self.calls.get_mut(&channel) else {
            return false;
        };
        call.room = devices.iter().copied().filter(|d| *d != me).collect();
        call.in_room = devices.contains(&me);
        // Held elsewhere: this server hears of the room only from its
        // devices.
        if call.held_on.is_some() && call.in_room != call.present_at.is_some() {
            let here = call.in_room;
            self.tell_presence(host, channel, here);
        }
        self.step_call(host, channel);
        true
    }

    /// The app has no connection to `channel`'s room for now: it doesn't see
    /// who leaves and who comes back, until it says anew who is there.
    fn call_room_unseen(&mut self, host: &mut CallHost<'_>, channel: Id) {
        if let Some(call) = self.calls.get_mut(&channel) {
            call.in_room = false;
            self.step_call(host, channel);
        }
    }

    /// Frames of `device` have come for a second and none opened (`blind`), or
    /// they open again. The app says the first each second while it is so.
    fn call_blind(
        &mut self,
        host: &mut CallHost<'_>,
        channel: Id,
        device: &PublicKey,
        blind: bool,
    ) -> bool {
        let now = host.now_ms();
        let keys = self.calls.get_mut(&channel).and_then(|c| c.keys.as_mut());
        if let Some(keys) = keys {
            keys.blind_to(device, blind, now);
            self.step_call(host, channel);
            true
        } else {
            false
        }
    }

    /// Tells the server this device is (`here`) or isn't in `channel`'s
    /// call held elsewhere.
    fn tell_presence(&mut self, host: &mut CallHost<'_>, channel: Id, here: bool) {
        let now = host.now_ms();
        if let Some(call) = self.calls.get_mut(&channel) {
            call.present_at = here.then_some(now);
        }
        if host.signed_in() {
            host.request(
                PendingCall::Presence,
                Request::CallPresence(pb::CallPresence { channel, here }),
            );
        }
    }

    /// Leaves the call on this device's own account and says why.
    fn leave_with(&mut self, host: &mut CallHost<'_>, channel: Id, message: &str) {
        self.forget_call(host, channel);
        host.event(Event::CallLeft {
            channel,
            message: message.into(),
        });
    }

    /// The log doesn't list this device now. The server takes it out of every
    /// call at once, as one that is removed: the person hears why first.
    fn calls_unlisted(&mut self, host: &mut CallHost<'_>) {
        let channels: Vec<Id> = self.calls.keys().copied().collect();
        for channel in channels {
            if host.unlisted_in(channel) {
                self.leave_with(host, channel, UNLISTED);
            }
        }
    }

    /// Drops `channel`'s call here, telling the server of a call held
    /// elsewhere that this device has left it.
    fn forget_call(&mut self, host: &mut CallHost<'_>, channel: Id) {
        let Some(call) = self.calls.remove(&channel) else {
            return;
        };
        host.invalidate_keys(channel);
        if call.held_on.is_some() && host.signed_in() {
            host.request(
                PendingCall::Presence,
                Request::CallPresence(pb::CallPresence {
                    channel,
                    here: false,
                }),
            );
        }
    }

    /// After reconnecting, or after the log moved: every call goes on.
    fn sync_calls(&mut self, host: &mut CallHost<'_>) {
        let channels: Vec<Id> = self.calls.keys().copied().collect();
        for channel in channels {
            let call = self.calls.get_mut(&channel).expect("listed above");
            call.allowed = None;
            // A server reached again may have taken the silence as leaving.
            let present = call.present_at.is_some();
            let asks = call.asked.is_some() && host.signed_in();
            if asks {
                self.ask_into_call(host, channel);
            }
            if present {
                self.tell_presence(host, channel, true);
            }
            self.step_call(host, channel);
        }
    }

    /// The connection dropped: nothing in flight will be answered.
    fn calls_disconnected(&mut self, host: &mut CallHost<'_>) {
        let channels: Vec<Id> = self.calls.keys().copied().collect();
        channels.into_iter().for_each(|c| self.step_call(host, c));
    }

    /// When a call next has something to do on its own (Unix ms).
    fn calls_wakeup(&self, now: u64) -> Option<u64> {
        let wakeup = |call: &Call| {
            let presence = call.present_at.map(|t| t + PRESENCE_EVERY_MS);
            let keys = call.keys.as_ref();
            let look = keys.is_some_and(CallKeys::waits).then_some(now + LOOK_MS);
            (presence.into_iter().chain(look))
                .chain(keys.and_then(|keys| keys.wakes))
                .min()
        };
        self.calls.values().filter_map(wakeup).min()
    }

    /// Lets time pass for calls: those with something due go on.
    fn calls_tick(&mut self, host: &mut CallHost<'_>) {
        let now = host.now_ms();
        let due = |call: &Call| {
            let wakes = call.keys.as_ref().and_then(|keys| keys.wakes);
            wakes.is_some_and(|t| t <= now)
        };
        let stepped: Vec<Id> = (self.calls.iter())
            .filter(|(_, call)| due(call))
            .map(|(id, _)| *id)
            .collect();
        for channel in stepped {
            self.step_call(host, channel);
        }
        let present: Vec<Id> = self
            .calls
            .iter()
            .filter(|(_, call)| {
                call.present_at
                    .is_some_and(|t| t + PRESENCE_EVERY_MS <= now)
            })
            .map(|(id, _)| *id)
            .collect();
        for channel in present {
            self.tell_presence(host, channel, true);
        }
    }

    /// Somebody's device in a call says something about keys.
    fn call_keys_came(&mut self, host: &mut CallHost<'_>, from: pb::CallKeysFrom) {
        let (channel, now) = (from.channel, host.now_ms());
        let party = PublicKey::from_bytes(&from.identity)
            .and_then(|identity| Ok((identity, PublicKey::from_bytes(&from.device)?)));
        let keys = self.calls.get_mut(&channel).and_then(|c| c.keys.as_mut());
        let message = pb::CallKeyMessage::decode(from.message.as_slice());
        if let (Ok((identity, device)), Ok(message), Some(keys)) = (party, message, keys) {
            keys.got(Party { identity, device }, message, now);
            self.step_call(host, channel);
        }
    }

    /// Does what `channel`'s call needs now ([`CallKeys::step`]).
    fn step_call(&mut self, host: &mut CallHost<'_>, channel: Id) {
        let now = host.now_ms();
        let Some(first) = host.log().first() else {
            return;
        };
        let place = CallPlace {
            community: entry_hash(first),
            channel,
        };
        let me = Party {
            identity: host.identity(),
            device: host.device_key(),
        };
        let fresh = |read: &u64| now < read + ALLOWED_MS;
        let Some(call) = self.calls.get(&channel) else {
            return;
        };
        if !call.allowed.as_ref().is_some_and(|(_, read)| fresh(read)) {
            let Some(readers) = host.readers(channel) else {
                // The log that says so may be the one from before a new entry,
                // but for one that no longer lists this device, which says why
                // itself ([`Engine::calls_unlisted`]).
                if host.signed_in() && !host.unlisted_in(channel) {
                    self.leave_with(host, channel, "You can no longer be in this call.");
                }
                return;
            };
            let call = self.calls.get_mut(&channel).expect("looked at above");
            call.allowed = Some((readers.devices, now));
        }
        let head = host.log().len() - 1;
        let head = (head as Id, entry_hash(&host.log()[head]));
        let log = host.log();
        let hash_at = |at: Id| log.get(usize::try_from(at).ok()?).map(entry_hash);
        let call = self.calls.get_mut(&channel).expect("looked at above");
        let (allowed, _) = call.allowed.as_ref().expect("read above");
        let keys = call.keys.get_or_insert_with(|| CallKeys::new(me, place));
        keys.step(&Around {
            now,
            allowed,
            room: &call.room,
            in_room: call.in_room,
            connected: host.signed_in(),
            current: host.current(),
            log: &hash_at,
            head,
            device: host.device_signing_key(),
        });
        let puts = std::mem::take(&mut keys.puts);
        let out = std::mem::take(&mut keys.out);
        let people = keys.people.take();
        let lacks = std::mem::take(&mut keys.lacks);
        if !puts.is_empty() {
            host.event(Event::CallKeys { channel, puts });
        }
        if let Some(mut people) = people {
            for person in people.iter_mut().filter(|p| p.identity.is_none()) {
                person.identity = host.whose_device(&person.device);
            }
            let me = me.identity;
            host.event(Event::CallPeople {
                channel,
                me,
                people,
            });
        }
        if lacks {
            host.fetch_entries();
        }
        if !out.is_empty() {
            let to = (out.into_iter())
                .map(|(device, message)| pb::CallKeysTo {
                    device: device.to_vec(),
                    message: message.encode_to_vec(),
                })
                .collect();
            host.request(
                PendingCall::Keys { channel },
                Request::SendCallKeys(pb::SendCallKeys { channel, to }),
            );
        }
    }

    fn answered(&mut self, host: &mut CallHost<'_>, reply: CallReply) {
        match reply {
            CallReply::Token { channel, token: t } => {
                if let Some(call) = self.calls.get_mut(&channel) {
                    call.held_on = None;
                    call.asked = None;
                    host.event(Event::CallToken {
                        channel,
                        url: t.livekit_url,
                        token: t.token,
                        room: t.room,
                    });
                }
            }
            CallReply::Ticket {
                channel,
                via,
                ticket,
            } => {
                let Some(call) = self.calls.get_mut(&channel) else {
                    return;
                };
                call.asked = None;
                if !host.may_hold_call(&via) {
                    // A server that would get this device's address,
                    // identity and keys, named by no one here.
                    self.leave_with(
                        host,
                        channel,
                        &format!(
                            "This call was sent to {}, which no one here calls home or keeps copies on, so this device didn't go.",
                            via
                        ),
                    );
                    return;
                }
                let redeem = host.redeem_ticket(&via, ticket);
                if let Some(call) = self.calls.get_mut(&channel) {
                    call.held_on = Some(via.clone());
                }
                host.event(Event::CallTicket {
                    channel,
                    via,
                    redeem,
                });
            }
            CallReply::Keys { channel, sent } => {
                let key = |bytes: &Vec<u8>| PublicKey::from_bytes(bytes).ok();
                let later: Vec<_> = sent.later.iter().filter_map(key).collect();
                let now = host.now_ms();
                let keys = self.calls.get_mut(&channel).and_then(|c| c.keys.as_mut());
                if let Some(keys) = keys {
                    keys.passed_on(&later, u64::from(sent.wait_ms).max(1), now);
                    self.step_call(host, channel);
                }
            }
            CallReply::JoinRefused { channel, error } => {
                if self.calls.contains_key(&channel) {
                    self.leave_with(host, channel, &error.message);
                }
            }
            CallReply::KeysRefused { channel, error } => {
                let code = ErrorCode::try_from(error.code).unwrap_or(ErrorCode::Unspecified);
                if shut_out(code) {
                    if self.calls.contains_key(&channel) {
                        self.leave_with(host, channel, &error.message);
                    }
                    return;
                }
                let (now, wait) = (host.now_ms(), u64::from(error.wait_ms).max(REFUSED_MS));
                let keys = self.calls.get_mut(&channel).and_then(|c| c.keys.as_mut());
                if let Some(keys) = keys {
                    keys.refused(wait, now);
                    self.step_call(host, channel);
                }
            }
        }
    }
}

impl Engine {
    // Call callbacks can enqueue requests and events. Some host callbacks
    // swap the state back into the engine and call functions that enter
    // Calls again, so never call this while Calls is already borrowed.
    fn with_calls<T>(&mut self, f: impl FnOnce(&mut Calls, &mut CallHost<'_>) -> T) -> T {
        let mut calls = std::mem::take(&mut self.calls);
        let result = f(&mut calls, &mut CallHost::new(self));
        self.calls = calls;
        result
    }

    pub(crate) fn calls_slept(&mut self, step: u64) {
        self.calls.calls_slept(step, self.out.clock.now_ms);
    }

    /// Joins `channel`'s call: asks the server for a LiveKit token ([`Event::CallToken`]), or for
    /// a ticket when the call is held elsewhere ([`Event::CallTicket`]),
    /// and from then on gives and gets its keys ([`Event::CallKeys`]).
    /// `via` is the server whose LiveKit this device
    /// would rather use, as the app measured (this server's own name for
    /// none other); the server keeps it only for the first device to join.
    /// Report LiveKit's participants with [`Engine::call_room`].
    pub fn join_call(&mut self, channel: Id, via: &str, now_ms: u64) {
        self.set_time(now_ms);
        if !self.member() || !self.is_call_channel(channel) {
            return self.fail(Some(channel), "There's no call here.");
        }
        if self.call_readers_with_me(channel).is_none() {
            let why = match self.unlisted_in(channel) {
                true => {
                    "Your account doesn't list this device right now, so it can't join this call. Try again in a moment."
                }
                false => "You can't join this call.",
            };
            return self.fail(Some(channel), why);
        }
        // The person wants it, however often they were in and out just now.
        self.news();
        self.with_calls(|calls, host| calls.join_call(host, channel, via));
        self.pump();
    }

    /// The devices LiveKit lists in `channel`'s room now (this device's
    /// own included or not), as the app reads them from LiveKit.
    pub fn call_room(&mut self, channel: Id, devices: &[PublicKey], now_ms: u64) {
        self.set_time(now_ms);
        if self.with_calls(|calls, host| calls.call_room(host, channel, devices)) {
            self.pump();
        }
    }

    /// The app has no connection to `channel`'s room for now: it doesn't see
    /// who leaves and who comes back, until it says anew who is there.
    pub fn call_room_unseen(&mut self, channel: Id) {
        self.with_calls(|calls, host| calls.call_room_unseen(host, channel));
    }

    /// Frames of `device` have come for a second and none opened (`blind`), or
    /// they open again. The app says the first each second while it is so.
    pub fn call_blind(&mut self, channel: Id, device: &PublicKey, blind: bool, now_ms: u64) {
        self.set_time(now_ms);
        if self.with_calls(|calls, host| calls.call_blind(host, channel, device, blind)) {
            self.pump();
        }
    }

    /// Leaves `channel`'s call: forgets its keys. The app leaves LiveKit's room
    /// itself.
    pub fn leave_call(&mut self, channel: Id, now_ms: u64) {
        self.set_time(now_ms);
        self.with_calls(|calls, host| calls.forget_call(host, channel));
        self.pump();
    }

    pub(crate) fn calls_unlisted(&mut self) {
        self.with_calls(Calls::calls_unlisted);
    }

    pub(crate) fn sync_calls(&mut self) {
        self.with_calls(Calls::sync_calls);
    }

    pub(crate) fn calls_disconnected(&mut self) {
        self.with_calls(Calls::calls_disconnected);
    }

    pub(crate) fn calls_wakeup(&self) -> Option<u64> {
        self.calls.calls_wakeup(self.out.clock.now_ms)
    }

    pub(crate) fn calls_tick(&mut self) {
        self.with_calls(Calls::calls_tick);
    }

    pub(crate) fn call_keys_came(&mut self, from: pb::CallKeysFrom) {
        self.with_calls(|calls, host| calls.call_keys_came(host, from));
    }

    pub(super) fn call_reply(&mut self, reply: CallReply) {
        self.with_calls(|calls, host| calls.answered(host, reply));
    }

    #[cfg(test)]
    pub(super) fn seed_call(&mut self, channel: Id) {
        self.calls.calls.entry(channel).or_default();
    }

    /// Whether `channel` has calls: a voice channel, or in a conversation
    /// any channel.
    pub(crate) fn is_call_channel(&self, channel: Id) -> bool {
        self.community.as_ref().is_some_and(|c| {
            let voice = |ch: &moose_core::community::Channel| {
                c.is_conversation() || ch.kind == moose_core::community::ChannelKind::Voice
            };
            c.channels.get(&channel).is_some_and(voice)
        })
    }

    /// Who may be in `channel`'s call at the log's head, if this device
    /// may, but for those let in against the rules.
    fn call_readers_with_me(&self, channel: Id) -> Option<Readers> {
        let c = self.community.as_ref()?;
        let mut readers = Readers::of_call(c, channel, &|_| None, self.out.clock.now);
        let me = self.identity();
        let devices = &mut readers.devices;
        devices.retain(|_, who| *who == me || !self.let_in(channel, who));
        readers
            .devices
            .contains_key(&self.device.device_key())
            .then_some(readers)
    }

    /// Whether this space's calls may be held at `via`: this server, or
    /// in a conversation the home of one of its members or a server its
    /// members named to keep copies, as this device's copy of the log
    /// says.
    fn may_hold_call(&self, via: &str) -> bool {
        if via == self.server_name() {
            return true;
        }
        let Ok(via) = moose_core::address::Host::parse(via) else {
            return false;
        };
        self.community.as_ref().is_some_and(|c| {
            c.is_conversation()
                && (c.replica_servers.contains(&via)
                    || c.members
                        .values()
                        .any(|m| m.identity.document().address.host() == &via))
        })
    }

    /// Whether this device has no place in `channel`'s call only as the log
    /// doesn't list it, though its member may be there: another device of the
    /// account removed it, which its person may refuse.
    fn unlisted_in(&self, channel: Id) -> bool {
        let may = self.community.as_ref().is_some_and(|c| {
            let theirs = c.channel_permissions(&self.identity(), channel, self.out.clock.now);
            theirs.contains(Permissions::VIEW_CHANNEL | Permissions::CONNECT)
        });
        may && !self.log_lists_this_device()
    }

    /// The member who has or had `device`, by the log.
    fn whose_device(&self, device: &PublicKey) -> Option<PublicKey> {
        let members = &self.community.as_ref()?.members;
        let of = |m: &moose_core::community::Member| {
            let mut devices = m.identity.document().devices.iter();
            devices.any(|d| d.device_key == *device)
        };
        members.iter().find(|(_, m)| of(m)).map(|(id, _)| *id)
    }
}

/// Whether a refusal says that this device has no place in the call, which
/// asking again never changes.
fn shut_out(code: ErrorCode) -> bool {
    matches!(
        code,
        ErrorCode::NotPermitted
            | ErrorCode::Banned
            | ErrorCode::NotAMember
            | ErrorCode::DeviceRevoked
    )
}

#[cfg(test)]
mod tests;
