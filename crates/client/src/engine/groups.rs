//! The engine's part in the channels' groups: what it lends them, the order of
//! what they do together with other modules, and what the app asks of them.

use moose_e2ee::encryption::Group;

use crate::divergence::Divergence;
use crate::groups::apart::Now;
use crate::groups::{Around, Groups, Online};
use crate::layout::Seen;
use crate::out::{Clock, Out};
use crate::presence::Presence;
use crate::session::Session;
use crate::*;

/// What groups may see of the engine.
fn around<'a>(
    keys: &'a Keys,
    device: &'a Device,
    session: &'a Session,
    seen: Seen<'a>,
    presence: &'a Presence,
    divergence: &Divergence,
    clock: Clock,
) -> Around<'a> {
    let statuses = &presence.statuses;
    Around {
        keys,
        device,
        session,
        seen,
        clock,
        online: Online {
            who: presence.online(),
            known: presence.online_known(),
            appears_offline: statuses.appears_offline(clock.now_ms),
            undecided_until: statuses.statuses_undecided_until(clock.now_ms),
        },
        log_differs: divergence.log_differs(),
    }
}

impl Engine {
    /// What the groups are read by.
    pub(crate) fn groups_around(&self) -> Around<'_> {
        around(
            &self.keys,
            &self.device,
            &self.session,
            self.seen(),
            &self.presence,
            &self.divergence,
            self.out.clock,
        )
    }

    /// The groups, to be changed, with what they may see and where what they
    /// ask and tell goes.
    pub(crate) fn groups_parts(&mut self) -> (&mut Groups, Around<'_>, &mut Out) {
        let seen = Seen {
            layout: &self.layout,
            replay: &self.replay,
            me: self.keys.identity.public(),
            device: self.device.device_key(),
            now: self.out.clock.now,
        };
        let around = around(
            &self.keys,
            &self.device,
            &self.session,
            seen,
            &self.presence,
            &self.divergence,
            self.out.clock,
        );
        (&mut self.groups, around, &mut self.out)
    }

    pub(crate) fn now_in(&self, channel: Id) -> Now {
        self.groups.now_in(&self.groups_around(), channel)
    }

    pub(crate) fn stands_in_another(&mut self, slot: Id, channel: Id) {
        let (groups, around, _) = self.groups_parts();
        let Some((now, ids)) = groups.stands_in_another(&around, slot, channel) else {
            return;
        };
        self.load_told(channel, ids);
        self.groups.ask_soon(channel, now);
    }

    /// The slot's group took a step.
    pub(crate) fn stepped(&mut self, slot: Id) {
        let group = self.groups.slots.get(&slot).and_then(|s| s.group.as_ref());
        let channels = group.map(Group::channels).unwrap_or_default();
        for channel in channels {
            let (groups, around, _) = self.groups_parts();
            let ids = groups.stepped_in(&around, slot, channel);
            self.load_told(channel, ids);
        }
    }

    pub(crate) fn stays_saved(&self) -> Vec<pb::ChannelStay> {
        self.groups.stays_saved()
    }

    pub(crate) fn restore_stays(&mut self, stays: &[pb::ChannelStay]) {
        self.groups.restore_stays(stays);
    }

    pub(crate) fn told_keys_wakeup(&self) -> Option<u64> {
        let ready = |channel| self.messages.ready(channel);
        self.groups.told_keys_wakeup(&self.groups_around(), ready)
    }

    /// Tells and asks for what is due.
    pub(crate) fn told_keys_tick(&mut self) {
        if self
            .told_keys_wakeup()
            .is_none_or(|at| self.out.clock.now_ms < at)
        {
            return;
        }
        let channels = self.groups.channels.keys().copied();
        let ready: Vec<Id> = channels.filter(|&c| self.messages.ready(c)).collect();
        for channel in ready {
            let (groups, around, _) = self.groups_parts();
            let (now, ask) = groups.ask_if_due(&around, channel);
            if let Some(content) = ask {
                self.outbox.push(channel, Outgoing::Control(content));
                self.sync_channel(channel);
            }
            if self.groups.tell_begins(channel, now) {
                self.sync_channel(channel);
            }
        }
    }

    pub(crate) fn tells_next(&mut self, channel: Id) -> Option<pb::Content> {
        let (groups, around, _) = self.groups_parts();
        groups.tells_next(&around, channel)
    }

    pub(crate) fn said(&mut self, channel: Id, content: &pb::Content, (id, at): (u64, u64)) {
        let (groups, around, out) = self.groups_parts();
        groups.said(&around, out, channel, content, (id, at));
    }

    pub(crate) fn unsaid(&mut self, channel: Id, content: &pb::Content, behind: bool) {
        let (groups, around, _) = self.groups_parts();
        groups.unsaid(&around, channel, content, behind);
    }

    pub(crate) fn keys_said(
        &mut self,
        channel: Id,
        (id, at): (u64, u64),
        (device, by, epoch): (PublicKey, PublicKey, u64),
        kind: &pb::content::Kind,
    ) {
        let (groups, around, _) = self.groups_parts();
        let ids = groups.keys_said(&around, channel, (id, at), (device, by, epoch), kind);
        self.load_told(channel, ids);
    }

    pub(crate) fn open_with_told(&mut self, channel: Id) {
        let (groups, around, _) = self.groups_parts();
        let ids = groups.open_with_told(&around, channel);
        self.load_told(channel, ids);
    }

    /// Reads again the texts `ids` of `channel`, which a key another member
    /// told may open.
    pub(crate) fn load_told(&mut self, channel: Id, ids: Vec<u64>) {
        if ids.is_empty() {
            return;
        }
        for ids in ids.chunks(MAX_PINS) {
            self.load_messages(channel, ids.to_vec());
        }
        self.unsettled_mut().keys_came(channel);
        self.ask_deletions(channel);
    }
}
