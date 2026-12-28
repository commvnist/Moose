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
use keys::{Around, CallKeys};
use moose_core::call_keys::{Party, Place as CallPlace};

pub(crate) mod keys;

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
pub(crate) struct Call {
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

impl Engine {
    /// The time went on by `step` (ms) since the engine last looked at it.
    pub(crate) fn calls_slept(&mut self, step: u64) {
        if step >= SLEPT_MS {
            let now = self.now_ms;
            let keys = self.calls.values_mut().filter_map(|c| c.keys.as_mut());
            keys.for_each(|keys| keys.slept(now));
        }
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
        if !self.member || !self.is_call_channel(channel) {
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
        // Joined again, it comes in anew: the app holds none of the keys that
        // it was given before.
        self.drop_call_requests(channel);
        let asked = Some(via.into());
        let call = Call {
            asked,
            ..Call::default()
        };
        self.calls.insert(channel, call);
        // Else [`Engine::sync_calls`] does it once it is signed in.
        if self.signed_in {
            self.ask_into_call(channel);
        }
        self.step_call(channel);
        self.pump();
    }

    fn ask_into_call(&mut self, channel: Id) {
        let asked = self.calls.get(&channel).and_then(|c| c.asked.clone());
        let mut waiting =
            (self.requests.values().map(|(p, _)| p)).chain(self.queue.iter().map(|(_, p, _)| p));
        if waiting.any(|p| matches!(p, Pending::CallToken { channel: c } if *c == channel)) {
            return;
        }
        let Some(via) = asked else { return };
        self.request(
            Pending::CallToken { channel },
            Request::JoinVoice(pb::JoinVoice { channel, via }),
        );
    }

    /// The devices LiveKit lists in `channel`'s room now (this device's
    /// own included or not), as the app reads them from LiveKit.
    pub fn call_room(&mut self, channel: Id, devices: &[PublicKey], now_ms: u64) {
        self.set_time(now_ms);
        let me = self.device.device_key();
        let Some(call) = self.calls.get_mut(&channel) else {
            return;
        };
        call.room = devices.iter().copied().filter(|d| *d != me).collect();
        call.in_room = devices.contains(&me);
        // Held elsewhere: this server hears of the room only from its
        // devices.
        if call.held_on.is_some() && call.in_room != call.present_at.is_some() {
            let here = call.in_room;
            self.tell_presence(channel, here);
        }
        self.step_call(channel);
        self.pump();
    }

    /// The app has no connection to `channel`'s room for now: it doesn't see
    /// who leaves and who comes back, until it says anew who is there.
    pub fn call_room_unseen(&mut self, channel: Id) {
        if let Some(call) = self.calls.get_mut(&channel) {
            call.in_room = false;
            self.step_call(channel);
        }
    }

    /// Frames of `device` have come for a second and none opened (`blind`), or
    /// they open again. The app says the first each second while it is so.
    pub fn call_blind(&mut self, channel: Id, device: &PublicKey, blind: bool, now_ms: u64) {
        self.set_time(now_ms);
        let now = self.now_ms;
        let keys = self.calls.get_mut(&channel).and_then(|c| c.keys.as_mut());
        if let Some(keys) = keys {
            keys.blind_to(device, blind, now);
            self.step_call(channel);
            self.pump();
        }
    }

    /// Tells the server this device is (`here`) or isn't in `channel`'s
    /// call held elsewhere.
    fn tell_presence(&mut self, channel: Id, here: bool) {
        let now = self.now_ms;
        if let Some(call) = self.calls.get_mut(&channel) {
            call.present_at = here.then_some(now);
        }
        if self.signed_in {
            self.request(
                Pending::CallPresence,
                Request::CallPresence(pb::CallPresence { channel, here }),
            );
        }
    }

    /// Leaves `channel`'s call: forgets its keys. The app leaves LiveKit's room
    /// itself.
    pub fn leave_call(&mut self, channel: Id, now_ms: u64) {
        self.set_time(now_ms);
        self.forget_call(channel);
        self.pump();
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
        let mut readers = Readers::of_call(c, channel, &|_| None, self.now);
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
        if via == self.server_name {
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

    /// Leaves the call on this device's own account and says why.
    fn leave_with(&mut self, channel: Id, message: &str) {
        self.forget_call(channel);
        self.events.push(Event::CallLeft {
            channel,
            message: message.into(),
        });
    }

    /// Whether this device has no place in `channel`'s call only as the log
    /// doesn't list it, though its member may be there: another device of the
    /// account removed it, which its person may refuse.
    fn unlisted_in(&self, channel: Id) -> bool {
        let may = self.community.as_ref().is_some_and(|c| {
            let theirs = c.channel_permissions(&self.identity(), channel, self.now);
            theirs.contains(Permissions::VIEW_CHANNEL | Permissions::CONNECT)
        });
        may && !self.log_lists_this_device()
    }

    /// The log doesn't list this device now. The server takes it out of every
    /// call at once, as one that is removed: the person hears why first.
    pub(crate) fn calls_unlisted(&mut self) {
        let channels: Vec<Id> = self.calls.keys().copied().collect();
        for channel in channels {
            if self.unlisted_in(channel) {
                self.leave_with(channel, UNLISTED);
            }
        }
    }

    /// Drops `channel`'s call here, telling the server of a call held
    /// elsewhere that this device has left it.
    fn forget_call(&mut self, channel: Id) {
        let Some(call) = self.calls.remove(&channel) else {
            return;
        };
        self.drop_call_requests(channel);
        if call.held_on.is_some() && self.signed_in {
            self.request(
                Pending::CallPresence,
                Request::CallPresence(pb::CallPresence {
                    channel,
                    here: false,
                }),
            );
        }
    }

    /// Has the answers to what `channel`'s call sent so far count for nothing.
    fn drop_call_requests(&mut self, channel: Id) {
        let asked = self.requests.values_mut().map(|(p, _)| p);
        for pending in asked.chain(self.queue.iter_mut().map(|(_, p, _)| p)) {
            if matches!(pending, Pending::CallKeys { channel: of } if *of == channel) {
                *pending = Pending::CallGone;
            }
        }
    }

    /// After reconnecting, or after the log moved: every call goes on.
    pub(crate) fn sync_calls(&mut self) {
        let channels: Vec<Id> = self.calls.keys().copied().collect();
        for channel in channels {
            let call = self.calls.get_mut(&channel).expect("listed above");
            call.allowed = None;
            // A server reached again may have taken the silence as leaving.
            let present = call.present_at.is_some();
            let asks = call.asked.is_some() && self.signed_in;
            if asks {
                self.ask_into_call(channel);
            }
            if present {
                self.tell_presence(channel, true);
            }
            self.step_call(channel);
        }
    }

    /// The connection dropped: nothing in flight will be answered.
    pub(crate) fn calls_disconnected(&mut self) {
        let channels: Vec<Id> = self.calls.keys().copied().collect();
        channels.into_iter().for_each(|c| self.step_call(c));
    }

    /// When a call next has something to do on its own (Unix ms).
    pub(crate) fn calls_wakeup(&self) -> Option<u64> {
        let now = self.now_ms;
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
    pub(crate) fn calls_tick(&mut self) {
        let now = self.now_ms;
        let due = |call: &Call| {
            let wakes = call.keys.as_ref().and_then(|keys| keys.wakes);
            wakes.is_some_and(|t| t <= now)
        };
        let stepped: Vec<Id> = (self.calls.iter())
            .filter(|(_, call)| due(call))
            .map(|(id, _)| *id)
            .collect();
        for channel in stepped {
            self.step_call(channel);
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
            self.tell_presence(channel, true);
        }
    }

    /// Somebody's device in a call says something about keys.
    pub(crate) fn call_keys_came(&mut self, from: pb::CallKeysFrom) {
        let (channel, now) = (from.channel, self.now_ms);
        let party = PublicKey::from_bytes(&from.identity)
            .and_then(|identity| Ok((identity, PublicKey::from_bytes(&from.device)?)));
        let keys = self.calls.get_mut(&channel).and_then(|c| c.keys.as_mut());
        let message = pb::CallKeyMessage::decode(from.message.as_slice());
        if let (Ok((identity, device)), Ok(message), Some(keys)) = (party, message, keys) {
            keys.got(Party { identity, device }, message, now);
            self.step_call(channel);
        }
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

    /// Does what `channel`'s call needs now ([`CallKeys::step`]).
    fn step_call(&mut self, channel: Id) {
        let now = self.now_ms;
        let Some(first) = self.log.first() else {
            return;
        };
        let place = CallPlace {
            community: entry_hash(first),
            channel,
        };
        let me = Party {
            identity: self.identity(),
            device: self.device.device_key(),
        };
        let fresh = |read: &u64| now < read + ALLOWED_MS;
        let Some(call) = self.calls.get(&channel) else {
            return;
        };
        if !call.allowed.as_ref().is_some_and(|(_, read)| fresh(read)) {
            let Some(readers) = self.call_readers_with_me(channel) else {
                // The log that says so may be the one from before a new entry,
                // but for one that no longer lists this device, which says why
                // itself ([`Engine::calls_unlisted`]).
                if self.signed_in && !self.unlisted_in(channel) {
                    self.leave_with(channel, "You can no longer be in this call.");
                }
                return;
            };
            let call = self.calls.get_mut(&channel).expect("looked at above");
            call.allowed = Some((readers.devices, now));
        }
        let head = self.log.len() - 1;
        let head = (head as Id, entry_hash(&self.log[head]));
        let log = &self.log;
        let hash_at = |at: Id| log.get(usize::try_from(at).ok()?).map(entry_hash);
        let call = self.calls.get_mut(&channel).expect("looked at above");
        let (allowed, _) = call.allowed.as_ref().expect("read above");
        let keys = call.keys.get_or_insert_with(|| CallKeys::new(me, place));
        keys.step(&Around {
            now,
            allowed,
            room: &call.room,
            in_room: call.in_room,
            connected: self.signed_in,
            current: self.signed_in && !self.fetching_entries,
            log: &hash_at,
            head,
            device: &self.keys.device,
        });
        let puts = std::mem::take(&mut keys.puts);
        let out = std::mem::take(&mut keys.out);
        let people = keys.people.take();
        let lacks = std::mem::take(&mut keys.lacks);
        if !puts.is_empty() {
            self.events.push(Event::CallKeys { channel, puts });
        }
        if let Some(mut people) = people {
            for person in people.iter_mut().filter(|p| p.identity.is_none()) {
                person.identity = self.whose_device(&person.device);
            }
            let me = me.identity;
            self.events.push(Event::CallPeople {
                channel,
                me,
                people,
            });
        }
        if lacks {
            self.fetch_entries();
        }
        if !out.is_empty() {
            let to = (out.into_iter())
                .map(|(device, message)| pb::CallKeysTo {
                    device: device.to_vec(),
                    message: message.encode_to_vec(),
                })
                .collect();
            self.request(
                Pending::CallKeys { channel },
                Request::SendCallKeys(pb::SendCallKeys { channel, to }),
            );
        }
    }

    pub(crate) fn call_answered(
        &mut self,
        pending: Pending,
        reply: Reply,
    ) -> Result<(), ClientError> {
        match (pending, reply) {
            (Pending::CallToken { channel }, Reply::VoiceToken(t)) => {
                if let Some(call) = self.calls.get_mut(&channel) {
                    call.held_on = None;
                    call.asked = None;
                    self.events.push(Event::CallToken {
                        channel,
                        url: t.livekit_url,
                        token: t.token,
                        room: t.room,
                    });
                }
            }
            (Pending::CallToken { channel }, Reply::CallTicket(issued)) => {
                let Some(ticket) = issued.ticket else {
                    return Err(ClientError::Malformed);
                };
                let Some(call) = self.calls.get_mut(&channel) else {
                    return Ok(());
                };
                call.asked = None;
                if !self.may_hold_call(&issued.via) {
                    // A server that would get this device's address,
                    // identity and keys, named by no one here.
                    self.leave_with(
                        channel,
                        &format!(
                            "This call was sent to {}, which no one here calls home or keeps copies on, so this device didn't go.",
                            issued.via
                        ),
                    );
                    return Ok(());
                }
                let presentation = pb::TicketPresentation {
                    ticket: Some(ticket),
                    via: issued.via.clone(),
                    time: self.now,
                    nonce: moose_core::keys::random_bytes::<16>().to_vec(),
                };
                let redeem = pb::RedeemTicket {
                    presentation: Some(
                        self.keys
                            .device
                            .sign(Purpose::TicketPresentation, presentation.encode_to_vec()),
                    ),
                    identity_document: Some(self.keys.document.clone()),
                };
                if let Some(call) = self.calls.get_mut(&channel) {
                    call.held_on = Some(issued.via.clone());
                }
                self.events.push(Event::CallTicket {
                    channel,
                    via: issued.via,
                    redeem: redeem.encode_to_vec(),
                });
            }
            (Pending::CallPresence, Reply::Ok(_)) | (Pending::CallGone, _) => {}
            (Pending::CallKeys { channel }, Reply::CallKeysSent(sent)) => {
                let key = |bytes: &Vec<u8>| PublicKey::from_bytes(bytes).ok();
                let later: Vec<_> = sent.later.iter().filter_map(key).collect();
                let now = self.now_ms;
                let keys = self.calls.get_mut(&channel).and_then(|c| c.keys.as_mut());
                if let Some(keys) = keys {
                    keys.passed_on(&later, u64::from(sent.wait_ms).max(1), now);
                    self.step_call(channel);
                }
            }
            _ => return Err(ClientError::Malformed),
        }
        Ok(())
    }

    pub(crate) fn call_failed(
        &mut self,
        pending: Pending,
        e: pb::Error,
    ) -> Result<(), ClientError> {
        let code = ErrorCode::try_from(e.code).unwrap_or(ErrorCode::Unspecified);
        match pending {
            // The next report, or the server's own expiry, settles it.
            Pending::CallPresence | Pending::CallGone => {}
            Pending::CallToken { channel } => {
                if self.calls.contains_key(&channel) {
                    self.leave_with(channel, &e.message);
                }
            }
            Pending::CallKeys { channel } if shut_out(code) => {
                if self.calls.contains_key(&channel) {
                    self.leave_with(channel, &e.message);
                }
            }
            Pending::CallKeys { channel } => {
                let (now, wait) = (self.now_ms, u64::from(e.wait_ms).max(REFUSED_MS));
                let keys = self.calls.get_mut(&channel).and_then(|c| c.keys.as_mut());
                if let Some(keys) = keys {
                    keys.refused(wait, now);
                    self.step_call(channel);
                }
            }
            _ => return Err(ClientError::Malformed),
        }
        Ok(())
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
mod tests {
    use super::*;
    use crate::opened::tests::{member, private, sight};
    use crate::tests::engine;
    use moose_core::community::invite_code_hash;
    use moose_core::keys::SigningKey;

    fn called(e: &Engine) -> Vec<&Pending> {
        let queued = e.queue.iter().map(|(_, p, _)| p);
        (e.requests.values().map(|(p, _)| p))
            .chain(queued)
            .collect()
    }

    #[test]
    fn whoever_is_let_in_against_the_rules_gets_no_key_and_the_call_goes_on() {
        let (mut r, by, mallory) = private();
        let channel = r.channel;
        let them = engine();
        let eve = SigningKey::from_seed(&them.keys.identity.to_seed());
        let invite = pb::CreateInvite {
            code_hash: invite_code_hash(b"eve").to_vec(),
            ..Default::default()
        };
        r.write(&by, Change::CreateInvite(invite), None);
        let join = pb::Join {
            invite_code: b"eve".to_vec(),
            identity_document: Some(them.keys.document.clone()),
            ..Default::default()
        };
        r.write(&eve, Change::Join(join), None);
        r.write(&mallory, sight(channel, member(&eve), true), None);
        let device = them.device.device_key();
        let all = Readers::of_call(r.log(), channel, &|_| None, r.e.now);
        assert!(all.devices.contains_key(&device));
        let mine = r.e.call_readers_with_me(channel).unwrap();
        assert!(!mine.devices.contains_key(&device));

        r.e.calls.insert(channel, Call::default());
        let me = r.e.device.device_key();
        let _ = r.e.take();
        let now = r.e.now_ms;
        r.e.call_room(channel, &[me, device], now);
        r.e.call_room(channel, &[me, device], now + keys::UNHEARD_MS);
        let (_, told) = r.e.take();
        let shown = told.iter().rev().find_map(|e| match e {
            Event::CallPeople { people, .. } => Some(people),
            _ => None,
        });
        let [eve_there] = &shown.unwrap()[..] else {
            panic!("{told:?}");
        };
        assert!(eve_there.shut_out && eve_there.device == device);
        assert_eq!(eve_there.identity, Some(eve.public()));
        let left = |e: &Event| matches!(e, Event::CallLeft { .. });
        assert!(!told.iter().any(left) && r.e.calls.contains_key(&channel));
        assert!(!(called(&r.e).iter()).any(|p| matches!(p, Pending::CallKeys { .. })));
    }

    #[test]
    fn whoever_joins_while_the_connection_is_gone_gets_in_once_it_is_back() {
        let of = |p: &Pending| matches!(p, Pending::CallToken { .. });
        let asked = |e: &Engine| called(e).into_iter().filter(|p| of(p)).count();
        for joined_before in [true, false] {
            println!("joined before it went: {joined_before}");
            let mut r = crate::names_keys::Read::owned();
            let channel = r.channel;
            let held = r.e.community.as_mut().unwrap();
            held.channels.get_mut(&channel).unwrap().kind =
                moose_core::community::ChannelKind::Voice;
            r.e.signed_in = joined_before;
            let now = r.e.now_ms;
            r.e.join_call(channel, "", now);
            assert_eq!(asked(&r.e), usize::from(joined_before));
            r.e.disconnected();
            assert_eq!(asked(&r.e), 0);
            r.e.signed_in = true;
            r.e.sync_calls();
            r.e.sync_calls();
            assert_eq!(asked(&r.e), 1);
            r.e.pump();
            r.answer(of, Reply::VoiceToken(pb::VoiceToken::default()));
            // Once in, the next connection asks for nothing.
            r.e.disconnected();
            r.e.signed_in = true;
            r.e.sync_calls();
            assert_eq!(asked(&r.e), 0);
        }
    }

    #[test]
    fn a_device_shut_out_of_a_call_leaves_it_and_asks_no_more() {
        for code in [
            ErrorCode::NotPermitted,
            ErrorCode::Banned,
            ErrorCode::NotAMember,
            ErrorCode::DeviceRevoked,
        ] {
            let mut e = engine();
            e.signed_in = true;
            e.calls.insert(7, Call::default());
            let refusal = pb::Error {
                code: code as i32,
                message: "No.".into(),
                ..Default::default()
            };
            let pending = Pending::CallKeys { channel: 7 };
            e.call_failed(pending, refusal).unwrap();
            assert!(e.calls.is_empty(), "{code:?}");
            assert_eq!(e.calls_wakeup(), None);
            let left = |event: &Event| matches!(event, Event::CallLeft { channel: 7, .. });
            assert!(e.events.iter().any(left));
        }
    }

    /// An app that joins anew has an empty keyring: it is given its key once
    /// more, and an answer to what it sent before counts for nothing.
    #[test]
    fn whoever_joins_a_call_anew_is_given_all_keys_anew() {
        let mut r = crate::names_keys::Read::owned();
        let channel = r.channel;
        let held = r.e.community.as_mut().unwrap();
        held.channels.get_mut(&channel).unwrap().kind = moose_core::community::ChannelKind::Voice;
        r.e.signed_in = true;
        let me = r.e.device.device_key();
        let mut keys = vec![];
        for _ in 0..2 {
            let now = r.e.now_ms;
            r.e.join_call(channel, "", now);
            r.e.call_room(channel, &[me], now);
            let (_, told) = r.e.take();
            let mut puts = told.into_iter().filter_map(|e| match e {
                Event::CallKeys { puts, .. } => Some(puts),
                _ => None,
            });
            let puts = puts.next().expect("its own key");
            assert_eq!(puts.iter().map(|p| p.device).collect::<Vec<_>>(), [me]);
            keys.push(puts[0].key);
        }
        assert_ne!(keys[0], keys[1]);
    }

    #[test]
    fn a_call_is_due_only_while_something_can_be_done_for_it() {
        let mut r = crate::names_keys::Read::owned();
        let channel = r.channel;
        let held = r.e.community.as_mut().unwrap();
        held.channels.get_mut(&channel).unwrap().kind = moose_core::community::ChannelKind::Voice;
        r.e.signed_in = true;
        let me = r.e.device.device_key();
        let mut now = r.e.now_ms;
        r.e.join_call(channel, "", now);
        r.e.call_room(channel, &[me], now);
        let _ = r.e.take();
        // Each time it wakes it does what was due: no turn after turn.
        let mut turns = 0;
        let end = now + 600_000;
        while let Some(at) = r.e.calls_wakeup().filter(|at| *at < end) {
            assert!(at > now, "due at {at}, looked at {now}");
            now = at;
            r.e.set_time(now);
            r.e.calls_tick();
            turns += 1;
            assert!(turns < 50, "{turns} times in {} ms", now + 600_000 - end);
        }
    }
}
