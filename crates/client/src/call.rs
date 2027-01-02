//! The calls this device is in.
//!
//! Each device in a call makes its own frame key and gives it to each device
//! that may hear it ([`keys`], docs/design/0014-call-keys.md). The app tells
//! the engine who LiveKit lists in the room ([`Engine::call_room`]) and whose
//! frames don't open ([`Engine::call_blind`]), and puts the keys the engine
//! gives it ([`Event::CallKeys`]) into LiveKit's keyring. No key of a call is
//! ever in saved state.
//!
//! What a call is decided by is lent to the calls ([`Around`]), and what they
//! ask and tell goes to [`Out`]. What leaves a call with something to do is
//! answered by which one it is ([`ToStep`]), and a step of a call stops where
//! the log is to be fetched ([`Stepped`]). The engine's part is in
//! `engine/calls.rs`.

use std::collections::{BTreeMap, BTreeSet};

use moose_core::call_keys::{Party, Place as CallPlace};
use moose_core::community::{Community, Id, entry_hash};
use moose_core::keys::{PublicKey, SigningKey};
use moose_core::permissions::Permissions;
use moose_proto::Message as _;
use moose_proto::v1::client_frame::Request;
use moose_proto::v1::{self as pb, ErrorCode, Signed};

use crate::groups::Groups;
use crate::out::{Clock, Out};
use crate::session::Session;
use crate::{Accounts, Event, Pending, Readers, Whose};
use keys::CallKeys;

pub(crate) mod keys;

/// Why this device left its calls when the log no longer listed it.
const UNLISTED: &str = "Your account stopped listing this device, so it left the call. If it still belongs to you, join again in a moment.";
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
    /// This device's way in is still asked for: asked again on the next
    /// connection.
    asked: bool,
}

/// What calls go by, and may not change.
pub(crate) struct Around<'a> {
    pub(crate) me: PublicKey,
    pub(crate) device: &'a SigningKey,
    pub(crate) session: &'a Session,
    pub(crate) community: Option<&'a Community>,
    pub(crate) accounts: &'a Accounts,
    pub(crate) log: &'a [Signed],
    pub(crate) groups: &'a Groups,
    /// Signed in, with a log as new as the server's.
    pub(crate) current: bool,
    /// The log's record of this account lists this device.
    pub(crate) listed: bool,
    /// The time as last given.
    pub(crate) clock: Clock,
}

impl Around<'_> {
    /// Why this device can't join `channel`'s call, where it can't.
    pub(crate) fn refuses_to_join(&self, channel: Id) -> Option<&'static str> {
        if !self.session.member() || !self.is_call_channel(channel) {
            return Some("There's no call here.");
        }
        if self.call_readers_with_me(channel).is_none() {
            return Some(match self.unlisted_in(channel) {
                true => {
                    "Your account doesn't list this device right now, so it can't join this call. Try again in a moment."
                }
                false => "You can't join this call.",
            });
        }
        None
    }

    /// Whether `channel` has calls: a voice channel, or in a conversation
    /// any channel.
    pub(crate) fn is_call_channel(&self, channel: Id) -> bool {
        self.community.is_some_and(|c| {
            let voice = |ch: &moose_core::community::Channel| {
                c.is_conversation() || ch.kind == moose_core::community::ChannelKind::Voice
            };
            c.channels.get(&channel).is_some_and(voice)
        })
    }

    /// Who signed what came, by the log and by what is known beside it.
    fn whose(&self) -> Whose<'_> {
        Whose {
            log: self.community,
            accounts: self.accounts,
        }
    }

    /// Who may be in `channel`'s call at the log's head, if this device
    /// may, but for those let in against the rules, and a device known to be
    /// taken off its account since.
    pub(crate) fn call_readers_with_me(&self, channel: Id) -> Option<Readers> {
        let c = self.community?;
        let mut readers = Readers::of_call(c, channel, &|_| None, self.clock.now);
        let me = self.me;
        let devices = &mut readers.devices;
        let whose = self.whose();
        devices.retain(|device, who| {
            whose.lists(who, device) && (*who == me || !self.groups.let_in(channel, who))
        });
        readers
            .devices
            .contains_key(&self.device.public())
            .then_some(readers)
    }

    /// Whether this device has no place in `channel`'s call only as the log
    /// doesn't list it, though its member may be there: another device of the
    /// account removed it, which its person may refuse.
    fn unlisted_in(&self, channel: Id) -> bool {
        let may = self.community.is_some_and(|c| {
            let theirs = c.channel_permissions(&self.me, channel, self.clock.now);
            theirs.contains(Permissions::VIEW_CHANNEL | Permissions::CONNECT)
        });
        may && !self.listed
    }

    /// The member who has or had `device`, by the log.
    fn whose_device(&self, device: &PublicKey) -> Option<PublicKey> {
        let members = &self.community?.members;
        let of = |m: &moose_core::community::Member| {
            m.account.device(device).is_some() || m.account.was_device(device)
        };
        members.iter().find(|(_, m)| of(m)).map(|(id, _)| *id)
    }
}

/// A call that is to be stepped next ([`Calls::step_call`]): the channel it is
/// in.
#[must_use = "the call is to be stepped"]
pub(crate) struct ToStep(pub(crate) Id);

/// What a step of a call leaves to be done: the keys to be passed on, and
/// whether the log is to be fetched before they go.
#[must_use = "the keys are still to be sent, and the log may be to fetch"]
pub(crate) struct Stepped {
    /// Somebody holds entries that this device's log lacks.
    pub(crate) lacks: bool,
    channel: Id,
    to: Vec<pb::CallKeysTo>,
}

impl Stepped {
    /// Asks the server to pass the keys on, if there are any.
    pub(crate) fn send(self, out: &mut Out) {
        let Stepped { channel, to, .. } = self;
        if !to.is_empty() {
            out.ask(
                Pending::Call(PendingCall::Keys { channel }),
                Request::SendCallKeys(pb::SendCallKeys { channel, to }),
            );
        }
    }
}

/// Call-specific state associated with an Engine request.
#[derive(Debug)]
pub(super) enum PendingCall {
    Token {
        channel: Id,
    },
    Keys {
        channel: Id,
    },
    /// A key request whose call ended. Keep its transport slot and payload.
    Gone,
}

pub(super) enum CallReply {
    Token { channel: Id, token: pb::VoiceToken },
    Keys { channel: Id, sent: pb::CallKeysSent },
    JoinRefused { channel: Id, error: pb::Error },
    KeysRefused { channel: Id, error: pb::Error },
}

/// The calls this device is in, and who the server says is in each
/// channel's. A restored engine starts with none.
#[derive(Default)]
pub(super) struct Calls {
    calls: BTreeMap<Id, Call>,
    /// Who LiveKit lists in each channel's call, as the server last said:
    /// (identity, device) pairs.
    voice: BTreeMap<Id, Vec<(PublicKey, PublicKey)>>,
    /// When (Unix ms) each call in `voice` was seen to start: only a call
    /// an event showed beginning on a connection whose calls were already
    /// known, so one found on connecting is never taken as new.
    call_started: BTreeMap<Id, u64>,
    /// The server answered `GetVoice` on this connection.
    voice_known: bool,
}

impl Calls {
    #[cfg(test)]
    pub(crate) fn seed(&mut self, channel: Id) {
        self.calls.entry(channel).or_default();
    }

    /// Who the server says is in each channel's call.
    pub(crate) fn voice(&self) -> &BTreeMap<Id, Vec<(PublicKey, PublicKey)>> {
        &self.voice
    }

    /// When (Unix ms) each call seen starting began.
    pub(crate) fn call_started(&self) -> &BTreeMap<Id, u64> {
        &self.call_started
    }

    /// The channels this device is in a call of.
    pub(crate) fn channels(&self) -> Vec<Id> {
        self.calls.keys().copied().collect()
    }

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
    pub(crate) fn calls_slept(&mut self, step: u64, now: u64) {
        if step >= SLEPT_MS {
            let keys = self.calls.values_mut().filter_map(|c| c.keys.as_mut());
            keys.for_each(|keys| keys.slept(now));
        }
    }

    /// Wishes to be in `channel`'s call.
    pub(crate) fn join_call(&mut self, around: &Around<'_>, out: &mut Out, channel: Id) -> ToStep {
        // Joined again, it comes in anew: the app holds none of the keys that
        // it was given before.
        out.requests.forget_call_keys(channel);
        let call = Call {
            asked: true,
            ..Call::default()
        };
        self.calls.insert(channel, call);
        // Else [`Engine::sync_calls`] does it once it is signed in.
        if around.session.signed_in() {
            self.ask_into_call(out, channel);
        }
        ToStep(channel)
    }

    fn ask_into_call(&mut self, out: &mut Out, channel: Id) {
        let asked = self.calls.get(&channel).is_some_and(|c| c.asked);
        if asked && !out.requests.asks_for_call_token(channel) {
            out.ask(
                Pending::Call(PendingCall::Token { channel }),
                Request::JoinVoice(pb::JoinVoice { channel }),
            );
        }
    }

    /// The devices LiveKit lists in `channel`'s room now (this device's
    /// own included or not), as the app reads them from LiveKit.
    #[must_use]
    pub(crate) fn call_room(
        &mut self,
        me: &PublicKey,
        channel: Id,
        devices: &[PublicKey],
    ) -> Option<ToStep> {
        let call = self.calls.get_mut(&channel)?;
        call.room = devices.iter().copied().filter(|d| d != me).collect();
        call.in_room = devices.contains(me);
        Some(ToStep(channel))
    }

    /// The app has no connection to `channel`'s room for now: it doesn't see
    /// who leaves and who comes back, until it says anew who is there.
    #[must_use]
    pub(crate) fn call_room_unseen(&mut self, channel: Id) -> Option<ToStep> {
        let call = self.calls.get_mut(&channel)?;
        call.in_room = false;
        Some(ToStep(channel))
    }

    /// Frames of `device` have come for a second and none opened (`blind`), or
    /// they open again. The app says the first each second while it is so.
    #[must_use]
    pub(crate) fn call_blind(
        &mut self,
        channel: Id,
        device: &PublicKey,
        blind: bool,
        now_ms: u64,
    ) -> Option<ToStep> {
        let keys = self.calls.get_mut(&channel).and_then(|c| c.keys.as_mut());
        keys.map(|keys| {
            keys.blind_to(device, blind, now_ms);
            ToStep(channel)
        })
    }

    /// Leaves the call on this device's own account and says why.
    fn leave_with(&mut self, out: &mut Out, channel: Id, message: &str) {
        self.forget_call(out, channel);
        out.tell(Event::CallLeft {
            channel,
            message: message.into(),
        });
    }

    /// The log doesn't list this device now. The server takes it out of every
    /// call at once, as one that is removed: the person hears why first.
    pub(crate) fn calls_unlisted(&mut self, around: &Around<'_>, out: &mut Out) {
        for channel in self.channels() {
            if around.unlisted_in(channel) {
                self.leave_with(out, channel, UNLISTED);
            }
        }
    }

    /// Drops `channel`'s call here.
    pub(crate) fn forget_call(&mut self, out: &mut Out, channel: Id) {
        if self.calls.remove(&channel).is_some() {
            out.requests.forget_call_keys(channel);
        }
    }

    /// After reconnecting, or after the log moved: `channel`'s call, which
    /// this device is in, goes on.
    pub(crate) fn sync_call(&mut self, around: &Around<'_>, out: &mut Out, channel: Id) -> ToStep {
        let call = self.calls.get_mut(&channel).expect("listed above");
        call.allowed = None;
        if around.session.signed_in() {
            self.ask_into_call(out, channel);
        }
        ToStep(channel)
    }

    /// When a call next has something to do on its own (Unix ms).
    pub(crate) fn calls_wakeup(&self, now: u64) -> Option<u64> {
        let wakeup = |call: &Call| {
            let keys = call.keys.as_ref()?;
            let look = keys.waits().then_some(now + LOOK_MS);
            look.into_iter().chain(keys.wakes).min()
        };
        self.calls.values().filter_map(wakeup).min()
    }

    /// The calls with something due by `now` (ms), to be stepped.
    #[must_use]
    pub(crate) fn calls_due(&self, now: u64) -> Vec<ToStep> {
        let due = |call: &Call| {
            let wakes = call.keys.as_ref().and_then(|keys| keys.wakes);
            wakes.is_some_and(|t| t <= now)
        };
        (self.calls.iter())
            .filter(|(_, call)| due(call))
            .map(|(id, _)| ToStep(*id))
            .collect()
    }

    /// Somebody's device in a call says something about keys.
    #[must_use]
    pub(crate) fn call_keys_came(&mut self, from: pb::CallKeysFrom, now: u64) -> Option<ToStep> {
        let channel = from.channel;
        let party = PublicKey::from_bytes(&from.identity)
            .and_then(|identity| Ok((identity, PublicKey::from_bytes(&from.device)?)));
        let keys = self.calls.get_mut(&channel).and_then(|c| c.keys.as_mut());
        let message = pb::CallKeyMessage::decode(from.message.as_slice());
        if let (Ok((identity, device)), Ok(message), Some(keys)) = (party, message, keys) {
            keys.got(Party { identity, device }, message, now);
            return Some(ToStep(channel));
        }
        None
    }

    /// Does what `channel`'s call needs now ([`CallKeys::step`]), but for
    /// what it returns.
    #[must_use]
    pub(crate) fn step_call(
        &mut self,
        around: &Around<'_>,
        out: &mut Out,
        channel: Id,
    ) -> Option<Stepped> {
        let now = around.clock.now_ms;
        let first = around.log.first()?;
        let place = CallPlace {
            community: entry_hash(first),
            channel,
        };
        let me = Party {
            identity: around.me,
            device: around.device.public(),
        };
        let fresh = |read: &u64| now < read + ALLOWED_MS;
        let call = self.calls.get(&channel)?;
        if !call.allowed.as_ref().is_some_and(|(_, read)| fresh(read)) {
            let Some(readers) = around.call_readers_with_me(channel) else {
                // The log that says so may be the one from before a new entry,
                // but for one that no longer lists this device, which says why
                // itself ([`Engine::calls_unlisted`]).
                if around.session.signed_in() && !around.unlisted_in(channel) {
                    self.leave_with(out, channel, "You can no longer be in this call.");
                }
                return None;
            };
            let call = self.calls.get_mut(&channel).expect("looked at above");
            call.allowed = Some((readers.devices, now));
        }
        let log = around.log;
        let head = log.len() - 1;
        let head = (head as Id, entry_hash(&log[head]));
        let hash_at = |at: Id| log.get(usize::try_from(at).ok()?).map(entry_hash);
        let call = self.calls.get_mut(&channel).expect("looked at above");
        let (allowed, _) = call.allowed.as_ref().expect("read above");
        let keys = call.keys.get_or_insert_with(|| CallKeys::new(me, place));
        keys.step(&keys::Around {
            now,
            allowed,
            room: &call.room,
            in_room: call.in_room,
            connected: around.session.signed_in(),
            current: around.current,
            log: &hash_at,
            head,
            device: around.device,
        });
        let puts = std::mem::take(&mut keys.puts);
        let to = std::mem::take(&mut keys.out);
        let people = keys.people.take();
        let lacks = std::mem::take(&mut keys.lacks);
        if !puts.is_empty() {
            out.tell(Event::CallKeys { channel, puts });
        }
        if let Some(mut people) = people {
            for person in people.iter_mut().filter(|p| p.identity.is_none()) {
                person.identity = around.whose_device(&person.device);
            }
            let me = me.identity;
            out.tell(Event::CallPeople {
                channel,
                me,
                people,
            });
        }
        let to = (to.into_iter())
            .map(|(device, message)| pb::CallKeysTo {
                device: device.to_vec(),
                message: message.encode_to_vec(),
            })
            .collect();
        Some(Stepped { lacks, channel, to })
    }

    /// Takes what the server answered.
    #[must_use]
    pub(crate) fn answered(
        &mut self,
        around: &Around<'_>,
        out: &mut Out,
        reply: CallReply,
    ) -> Option<ToStep> {
        match reply {
            CallReply::Token { channel, token: t } => {
                if let Some(call) = self.calls.get_mut(&channel) {
                    call.asked = false;
                    out.tell(Event::CallToken {
                        channel,
                        url: t.livekit_url,
                        token: t.token,
                        room: t.room,
                    });
                }
            }
            CallReply::Keys { channel, sent } => {
                let key = |bytes: &Vec<u8>| PublicKey::from_bytes(bytes).ok();
                let later: Vec<_> = sent.later.iter().filter_map(key).collect();
                let now = around.clock.now_ms;
                let keys = self.calls.get_mut(&channel).and_then(|c| c.keys.as_mut());
                if let Some(keys) = keys {
                    keys.passed_on(&later, u64::from(sent.wait_ms).max(1), now);
                    return Some(ToStep(channel));
                }
            }
            CallReply::JoinRefused { channel, error } => {
                if self.calls.contains_key(&channel) {
                    self.leave_with(out, channel, &error.message);
                }
            }
            CallReply::KeysRefused { channel, error } => {
                let code = ErrorCode::try_from(error.code).unwrap_or(ErrorCode::Unspecified);
                if shut_out(code) {
                    if self.calls.contains_key(&channel) {
                        self.leave_with(out, channel, &error.message);
                    }
                    return None;
                }
                let now = around.clock.now_ms;
                let wait = u64::from(error.wait_ms).max(REFUSED_MS);
                let keys = self.calls.get_mut(&channel).and_then(|c| c.keys.as_mut());
                if let Some(keys) = keys {
                    keys.refused(wait, now);
                    return Some(ToStep(channel));
                }
            }
        }
        None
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
