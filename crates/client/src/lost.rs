//! Names whose key this device was never given. The key a community's names
//! are sealed with comes from the identity that named it, so someone who
//! made one and changed their keys may hold none, and only a message from
//! someone who holds it brings it back. Whoever manages the community may
//! name a new key on top of none, and write the names again under it:
//!
//! - by any change that writes a name, where nobody is left who could hold
//!   the older one and send it ([`Engine::names_lost`]);
//! - by saying so, whoever else is there ([`Engine::change_anew`]).
//!
//! Any other member who may change their own nickname may do so too, once
//! three days went by in which no message brought a key
//! ([`Engine::name_anew`]): so a group whose key nobody holds, or a
//! conversation of two, gets its names back. The entry writes that member's
//! nickname again, which every release follows, and everyone is shown who
//! named the key ([`Engine::named_anew`]).
//!
//! The first is taken as sure only where the log, which its members signed,
//! has this account as its only member, with this device alone, and each
//! text channel's group, as far as the server has ordered it, holds this
//! device alone. Both wait for what is still on its way: entries, and the
//! channels' newest messages, since keys travel in messages alone. A server
//! that keeps an entry back from this device can't have one signed here
//! stand beside it. If the older key turns up after all, whoever holds both
//! joins them ([`crate::leaving`]).

use moose_core::community::Community;
use moose_core::identity::{self, Document};
use moose_core::keys::PublicKey;
use moose_core::names;
use moose_core::permissions::Permissions;
use moose_proto::v1 as pb;
use moose_proto::v1::community_entry::Change;

use crate::{Engine, Id, Keep, Pending};

/// How long a member who manages nothing waits for a message from someone
/// who can read the names: over a weekend. Naming anew takes nothing from
/// anyone who can: the next app that holds both keys joins them.
const NAMED_ANEW_AFTER_MS: u64 = 3 * 24 * 60 * 60 * 1000;

/// How long the newest names key has to come by itself, with the welcome into
/// a channel or a message there, before it is asked for; after each time
/// nobody told it, that many times longer, [`NAMES_ASKS`] times a connection.
const NAMES_ASK_AFTER_MS: u64 = 10_000;
const NAMES_ASK_LONGER: u64 = 30;
const NAMES_ASKS: u32 = 3;

const OR_ANEW: &str = "The names here can't be read on this device. A message from someone who can read them brings them back, or you can name everything anew.";
const NOT_YET: &str = "The names here can't be read on this device yet. Try again once it is connected and has read the newest messages.";
/// Said once such an entry was refused twice.
const NOT_NAMED: &str = "The names couldn't be named anew just now. Try again in a moment.";
const BY_MESSAGE: &str = "The names here can't be read on this device. A message from someone who can read them brings them back.";

impl Engine {
    /// Whether names here can't be opened any more by anyone, and this
    /// person may write them again: true until this device holds every names
    /// key the log names, or someone else comes.
    pub fn names_lost(&self) -> bool {
        let Some(c) = &self.community else {
            return false;
        };
        let lacks = |id| self.names_keys.get(id).is_none();
        c.names_ids.iter().any(lacks) && self.manages(c) && self.is_alone(c)
    }

    /// Whether [`Engine::change_anew`] would name a new key: this device
    /// holds none that the log names, though it is in step and has read the
    /// newest messages, and its member manages the community. Someone else
    /// may hold one.
    pub fn may_name_anew(&self) -> bool {
        let Some(c) = &self.community else {
            return false;
        };
        c.names_key_newest.is_some()
            && self.names_keys.roots().is_empty()
            && self.manages(c)
            && self.has_read_all()
    }

    /// Whether this device is in step and has read the newest messages.
    fn has_read_all(&self) -> bool {
        let channels = self.text_channels();
        self.log_is_settled() && channels.iter().all(|(ch, _)| self.has_read(*ch))
    }

    /// From when on this member may name the names anew though they manage
    /// nothing here ([`Engine::name_anew`]), Unix ms: nobody who can read
    /// them came in all that time, nor did anyone name a key, who tells it.
    /// None where they never may, or needn't.
    pub fn may_name_anew_at(&self) -> Option<u64> {
        let c = self.community.as_ref()?;
        let may = c.names_key_newest.is_some()
            && self.names_keys.roots().is_empty()
            && !self.manages(c)
            && c.base_permissions(&self.identity())
                .contains(Permissions::CHANGE_NICKNAME)
            && self.has_read_all();
        let steps = c.names_steps.values();
        let named = steps.map(|s| s.at.saturating_mul(1000)).max();
        let since = self.names_lacked_since.filter(|_| may)?;
        Some(
            since
                .max(named.unwrap_or(0))
                .saturating_add(NAMED_ANEW_AFTER_MS),
        )
    }

    /// Notes from when on this device lacks every key of the names here.
    pub(crate) fn note_names_lacked(&mut self) {
        let named = |c: &Community| c.names_key_newest.is_some();
        let lacks = self.member
            && self.names_keys.roots().is_empty()
            && self.community.as_ref().is_some_and(named);
        if lacks && self.names_lacked_since.is_none() {
            if self.has_read_all() {
                self.names_lacked_since = Some(self.now_ms);
                self.keep(Keep::Soon);
            }
        } else if !lacks {
            self.names_lacked_since = None;
        }
    }

    /// Asks for the newest names key where this device lacks it still: whoever
    /// let it in may have lacked it too, or have an app of 0.10.0, which
    /// tells it in messages alone. It asks as for older keys of a channel, as
    /// every message carries the names keys, so the answer does.
    pub(crate) fn ask_for_names(&mut self) {
        let newest = self.community.as_ref().and_then(|c| c.names_key_newest);
        let lacks = newest.is_some_and(|id| self.names_keys.get(&id).is_none());
        let may = self.signed_in && self.member && !self.is_reading();
        if !lacks || !may || self.names_asked >= NAMES_ASKS {
            self.names_ask_at = None;
            return;
        }
        let now = self.now_ms;
        let at = *self.names_ask_at.get_or_insert(now + NAMES_ASK_AFTER_MS);
        if now < at {
            return;
        }
        let mut channels = self.text_channels().into_iter().map(|(ch, _)| ch);
        let channel = channels.find(|&ch| !self.fetching_entries && self.may_answer(ch));
        let Some(channel) = channel else {
            self.names_ask_at = Some(now + NAMES_ASK_AFTER_MS);
            return;
        };
        // One that names somebody is answered by others too, should whoever
        // takes it on lack the key; this device's own is no member's.
        let me = self.device.device_key();
        let not_from: &[PublicKey] = if self.names_asked == 0 { &[] } else { &[me] };
        self.ask_for_keyring(channel, None, not_from);
        self.names_ask_at =
            Some(now + NAMES_ASK_AFTER_MS * NAMES_ASK_LONGER.pow(self.names_asked + 1));
        self.names_asked += 1;
    }

    /// Whether another device in `channel`'s group could answer this one.
    fn may_answer(&self, channel: Id) -> bool {
        let group = self.slot_of(channel).and_then(|slot| self.slots.get(&slot));
        let others = (group.and_then(|s| s.group.as_ref()))
            .is_some_and(|g| g.members().len() > 1 && g.channel_epoch(channel).is_some());
        others && self.reads_history(channel) && self.may_send(channel)
    }

    /// Names a new key for the names here, by a change this member may make
    /// already and that changes nothing else, so that new names can be read
    /// and written again. False, changing nothing, before
    /// [`Engine::may_name_anew_at`].
    pub fn name_anew(&mut self, now_ms: u64) -> bool {
        self.set_time(now_ms);
        if self.may_name_anew_at().is_none_or(|at| now_ms < at) {
            return false;
        }
        let change = self.community.as_ref().and_then(|c| self.nickname_anew(c));
        let Some(change) = change.filter(|_| !self.names_go_anew()) else {
            return false;
        };
        self.changes.push_back(change.into());
        self.submit_next();
        self.pump();
        true
    }

    /// The server refused such an entry, or another came first: the same
    /// goes once more where it still may, and then its member is told.
    pub(crate) fn not_named_anew(&mut self, stale: bool) {
        if stale && !self.retried {
            self.retried = true;
            let me = self.identity().to_vec();
            let again = Change::SetNickname(pb::SetNickname {
                member: me,
                nickname: names::PLACEHOLDER.to_owned(),
                sealed_nickname: vec![0],
            });
            // Written as the log has it by then ([`Engine::nickname_anew`]).
            self.changes.push_front(again.into());
            return self.fetch_entries();
        }
        self.retried = false;
        self.fail(None, NOT_NAMED);
        self.submit_next();
    }

    /// Whether such a change is on its way.
    fn names_go_anew(&self) -> bool {
        let waiting = self.changes.iter().chain(&self.submitted);
        waiting
            .into_iter()
            .any(|a| self.renews_names_key(&a.change))
    }

    /// This member's own nickname written again, for the entry that names a
    /// key on top of none and shows nobody another name: sealed as it is, or
    /// as `[0]`, to be sealed under that key. None once that isn't theirs to
    /// do.
    pub(crate) fn nickname_anew(&self, c: &Community) -> Option<Change> {
        self.may_name_anew_at().filter(|&at| self.now_ms >= at)?;
        let me = self.identity();
        let member = c.members.get(&me)?;
        let sealed_nickname = match member.sealed_nickname.as_slice() {
            [] => vec![0],
            sealed => sealed.to_vec(),
        };
        Some(Change::SetNickname(pb::SetNickname {
            member: me.to_vec(),
            nickname: names::other_placeholder(&member.nickname).to_owned(),
            sealed_nickname,
        }))
    }

    /// Who last named a names key that opens none of those before it, and
    /// when, Unix seconds: older names stay closed to whoever lacks theirs.
    pub fn named_anew(&self) -> Option<(PublicKey, u64)> {
        let c = self.community.as_ref()?;
        let first = c.names_ids.first();
        let anew = c.names_steps.values();
        let anew = anew.filter(|s| s.older.is_empty() && first != Some(&s.id));
        let last = anew.max_by_key(|s| s.order)?;
        Some((last.by, last.at))
    }

    /// As [`Engine::change`], by someone who said that names are to be
    /// written anew though others may still open those there are: where this
    /// device holds no names key ([`Engine::may_name_anew`]), a change that
    /// writes a name names one. Where it holds one by the time the change
    /// goes out, that seals the name as ever.
    pub fn change_anew(&mut self, change: Change, now_ms: u64) -> bool {
        self.queue_change(change, now_ms, true)
    }

    /// Whether `change` may name a key on top of none.
    pub(crate) fn may_start_over(&self, change: &Change) -> bool {
        self.names_lost() || (self.anew.contains(change) && self.may_name_anew())
    }

    /// Why a change that writes a name is refused where this device holds no
    /// names key, and what helps.
    pub(crate) fn no_names_key(&self) -> &'static str {
        let manages = self.community.as_ref().is_some_and(|c| self.manages(c));
        match (manages, self.may_name_anew()) {
            (_, true) => OR_ANEW,
            (true, false) => NOT_YET,
            (false, false) => BY_MESSAGE,
        }
    }

    fn manages(&self, c: &Community) -> bool {
        let me = self.identity();
        c.kind == pb::SpaceKind::Community
            && c.is_member(&me)
            && c.base_permissions(&me).contains(Permissions::MANAGE_SERVER)
    }

    fn is_alone(&self, c: &Community) -> bool {
        let me = self.identity();
        let log = c.members.keys().eq([&me])
            && c.members[&me]
                .identity
                .document()
                .is_only(self.device_key());
        // One listed since, which the log doesn't hold yet, counts too.
        let own = identity::verify_document(&self.keys.document);
        log && own.is_ok_and(|d| d.is_only(self.device_key()))
            && self.log_is_settled()
            && crate::telling::text_channels(c).all(|ch| self.reads_alone(ch))
    }

    /// Nothing says that this device's log is behind, or another than the
    /// one others follow.
    fn log_is_settled(&self) -> bool {
        self.signed_in
            && self.member
            && !self.is_reading()
            && !self.fetching_entries
            && !self.giving_back()
            && !self.log_differs()
            && self.lost_branch.is_empty()
            && self.heads_settled()
    }

    /// Whether this device has read what was last written in `channel`.
    fn has_read(&self, channel: Id) -> bool {
        let slot = self.slot_of(channel).and_then(|slot| self.slots.get(&slot));
        let (Some(s), Some(ch)) = (slot, self.channels.get(&channel)) else {
            return false;
        };
        s.group.as_ref().is_some_and(|g| g.is_active())
            && !s.unordered
            && s.beyond.is_none()
            && ch.ready
            && ch.newest_read
            && ch.early.is_empty()
            && !self.asked(|p| matches!(p, Pending::ControlRows { channel: of } if *of == channel))
    }

    /// Whether, besides, the group that carries `channel` holds this device
    /// alone.
    fn reads_alone(&self, channel: Id) -> bool {
        let Some(slot) = self.slot_of(channel) else {
            return false;
        };
        let group = self.slots.get(&slot).and_then(|s| s.group.as_ref());
        self.has_read(channel)
            && group.is_some_and(|g| {
                g.members() == [(self.identity(), self.device_key())]
                    && g.head()
                        .is_some_and(|h| h.sequence >= self.slot_newest(slot))
            })
            && !self.asked(|p| {
                // An answer about segments may have commits waiting for it.
                matches!(p, Pending::Commits { slot: of, .. } | Pending::Segments { slot: of, .. } if *of == slot)
            })
    }

    /// Whether the server still owes an answer to such a request.
    fn asked(&self, such: impl Fn(&Pending) -> bool) -> bool {
        let sent = self.requests.values().map(|(p, _)| p);
        sent.chain(self.queue.iter().map(|(_, p, _)| p)).any(such)
    }
}

trait Only {
    /// Whether `device` is the only one listed.
    fn is_only(&self, device: PublicKey) -> bool;
}

impl Only for Document {
    fn is_only(&self, device: PublicKey) -> bool {
        let listed = self.devices.iter().map(|d| d.device_key);
        let mut listed = listed.filter(|d| !self.revoked.contains(d));
        listed.next() == Some(device) && listed.next().is_none()
    }
}
