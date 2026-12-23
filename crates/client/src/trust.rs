//! How far to trust the community's log, from moderators' attestations.
//!
//! Each member signs, at most hourly while online, an attestation of the
//! log head it holds; the server keeps each member's latest. A server that
//! hides a kick from some members must also hide every moderator's
//! attestation from them, so a member that hears from neither the owner nor
//! two other moderators for a day is warned, and after a week sending pauses in channels @everyone
//! can't view, where a hidden kick would let a removed member read.

use std::collections::BTreeMap;

use moose_core::community::{Attested, Id, sign_attestation, verify_attestation};
use moose_core::gossip::{
    self, ATTESTED_AHEAD_SECONDS, PAUSE_AFTER_SECONDS, Trust, WARN_AFTER_SECONDS,
    moderator_last_seen,
};
use moose_core::keys::PublicKey;
use moose_proto::v1::{self as pb, Signed, client_frame::Request};

use crate::{Engine, Event, Notice, Pending};

/// How often this member attests while online (ms).
const ATTEST_EVERY_MS: u64 = 60 * 60 * 1000;
/// How often one in charge who appears offline does, where nobody else in
/// charge did meanwhile.
const HIDDEN_EVERY_SECONDS: u64 = 20 * 60 * 60;
/// How long the stored attestations and this connection's own may take
/// (ms); past this, trust is judged from those heard, so a server that
/// never answers can't keep the warning from showing.
const LOAD_WAIT_MS: u64 = 10_000;

/// Attestation state of one connection.
#[derive(Debug, Default)]
pub(crate) struct Attestations {
    /// Each member's newest verified attestation, by identity.
    latest: BTreeMap<PublicKey, Attested>,
    /// Each member's earliest one dated further ahead than counts: kept
    /// until it does, for a device whose clock runs slow.
    early: BTreeMap<PublicKey, Attested>,
    /// When this member last attested on this connection (ms).
    attested_ms: Option<u64>,
    /// The stored attestations were asked for on this connection, with
    /// when the answer is due (ms).
    fetched: bool,
    due_ms: Option<u64>,
    /// The stored attestations' answer came (or failed).
    stored_done: bool,
    /// This connection's own attestation awaits the server's answer.
    own_pending: bool,
    /// Both answers came (or failed, or `due_ms` passed): trust is shown
    /// only from then, so a reconnect doesn't flash a warning that the
    /// stored attestations, or a returning moderator's own, would clear.
    loaded: bool,
    /// The trust last shown.
    shown: Option<Trust>,
}

impl Attestations {
    /// What a new connection starts from: attestations already heard stay.
    pub(crate) fn reconnected(&mut self) {
        self.attested_ms = None;
        self.fetched = false;
        self.due_ms = None;
        self.stored_done = false;
        self.own_pending = false;
        self.loaded = false;
    }

    /// Takes in `signer`'s attestation, heard at `now`.
    fn take(&mut self, signer: PublicKey, a: Attested, now: u64) {
        let ahead = gossip::dated_ahead(&a, now);
        let kept = if ahead {
            &mut self.early
        } else {
            &mut self.latest
        };
        let better = kept
            .get(&signer)
            .is_none_or(|old| (a.created_at > old.created_at) != ahead);
        if better {
            kept.insert(signer, a);
        }
    }

    /// Counts each early one whose time has come.
    fn settle(&mut self, now: u64) {
        let ripe: Vec<_> = self
            .early
            .extract_if(.., |_, a| !gossip::dated_ahead(a, now))
            .collect();
        for (signer, a) in ripe {
            self.take(signer, a, now);
        }
    }

    /// Those that may count, by signer.
    fn heard(&self) -> Vec<(PublicKey, Attested)> {
        self.latest.iter().map(|(k, a)| (*k, a.clone())).collect()
    }
}

impl Engine {
    /// Once the log is caught up: fetch the stored attestations, attest
    /// if due, and show the trust that follows.
    pub(crate) fn attest_if_due(&mut self) {
        if !self.member || !self.signed_in {
            return;
        }
        if !self.attestations.fetched {
            self.attestations.fetched = true;
            self.attestations.due_ms = Some(self.now_ms + LOAD_WAIT_MS);
            self.request(
                Pending::Attestations,
                Request::GetAttestations(pb::GetAttestations {}),
            );
        }
        if !self.attestations.loaded
            && self
                .attestations
                .due_ms
                .is_some_and(|due| self.now_ms >= due)
        {
            self.update_trust_loaded();
        }
        let due = self
            .attestations
            .attested_ms
            .is_none_or(|at| self.now_ms >= at + ATTEST_EVERY_MS);
        // One who appears offline is told of by this alone: not before it is
        // known that they don't, and then only as the log needs it.
        let offline = self.appears_offline();
        let stored = self.attestations.stored_done;
        let speaks = due
            && match offline {
                None => false,
                Some(true) => stored && self.needed_though_hidden(),
                Some(false) => true,
            };
        if due && offline.is_none() {
            self.attestations.own_pending = true;
        }
        if due && !speaks && offline == Some(true) && stored {
            // Looked at again in an hour.
            self.attestations.attested_ms = Some(self.now_ms);
            self.own_answered();
        }
        if let (true, Some(c)) = (speaks, &self.community) {
            self.attestations.attested_ms = Some(self.now_ms);
            self.attestations.own_pending = true;
            let signed = sign_attestation(&self.keys.identity, c, self.now);
            self.request(
                Pending::Attest(signed.clone()),
                Request::Attest(pb::Attest {
                    attestation: Some(signed),
                }),
            );
        }
        self.update_trust();
    }

    /// Whether nobody in charge said lately what the log holds, so that
    /// this member, who is, says it though they appear offline.
    fn needed_though_hidden(&self) -> bool {
        let (Some(c), me) = (&self.community, self.identity()) else {
            return false;
        };
        let lately = |at: u64| self.now < at.saturating_add(HIDDEN_EVERY_SECONDS);
        let heard = self.attestations.heard();
        let own = heard.iter().find(|(k, _)| *k == me);
        c.base_permissions(&me).intersects(gossip::MODERATION)
            && !own.is_some_and(|(_, a)| lately(a.created_at))
            && !moderator_last_seen(c, &self.log, &heard, &me, self.now).is_some_and(lately)
    }

    /// The server kept this member's attestation.
    pub(crate) fn attested(&mut self, signed: &Signed) {
        let me = self.identity();
        self.heard_attestation(me, signed);
        self.own_answered();
    }

    /// The server refused or lost this member's attestation.
    pub(crate) fn attest_failed(&mut self) {
        self.own_answered();
    }

    fn own_answered(&mut self) {
        self.attestations.own_pending = false;
        self.load_if_answered();
    }

    /// Trust loads once the stored attestations and this connection's own
    /// have both been answered.
    fn load_if_answered(&mut self) {
        let a = &self.attestations;
        if !a.loaded && a.stored_done && !a.own_pending {
            self.update_trust_loaded();
        }
    }

    /// An attestation from the server, stored or just made.
    pub(crate) fn heard_attestation(&mut self, signer: PublicKey, signed: &Signed) {
        let Some(c) = &self.community else { return };
        let Ok(a) = verify_attestation(c, &signer, signed) else {
            return;
        };
        if a.head_sequence > c.head_sequence {
            // The server holds that head; it counts once replayed.
            self.fetch_entries();
        }
        self.attestations.settle(self.now);
        self.attestations.take(signer, a, self.now);
        self.update_trust();
    }

    /// The server couldn't give the stored attestations: trust is judged
    /// from those heard so far.
    pub(crate) fn attestations_failed(&mut self) {
        self.attestations.stored_done = true;
        self.load_if_answered();
    }

    /// The stored attestations: judged together, once all are in.
    pub(crate) fn stored_attestations(&mut self, a: pb::Attestations) {
        for event in a.attestations {
            let (Ok(signer), Some(signed)) =
                (PublicKey::from_bytes(&event.signer), event.attestation)
            else {
                continue;
            };
            self.heard_attestation(signer, &signed);
        }
        self.attestations.stored_done = true;
        self.load_if_answered();
    }

    fn update_trust_loaded(&mut self) {
        // Judged before held texts are sealed.
        self.attestations.loaded = true;
        self.update_trust();
        self.trust_loaded();
    }

    /// The trust the log has now, if this device is a member.
    pub(crate) fn trust(&self) -> Option<Trust> {
        let (c, true) = (self.community.as_ref()?, self.member) else {
            return None;
        };
        let joined = c.members.get(&self.identity())?.joined_at;
        let heard = self.attestations.heard();
        let last = moderator_last_seen(c, &self.log, &heard, &self.identity(), self.now);
        Some(gossip::trust(c.kind, self.now, last, joined))
    }

    #[cfg(test)]
    pub(crate) fn attestations_loaded(&self) -> bool {
        self.attestations.loaded
    }

    /// Shows the trust when it changes.
    pub(crate) fn update_trust(&mut self) {
        self.attestations.settle(self.now);
        if !self.attestations.loaded {
            return;
        }
        let Some(trust) = self.trust() else { return };
        if self.attestations.shown != Some(trust) {
            // A community trusted from the start says nothing.
            if self.attestations.shown.is_some() || trust != Trust::Fine {
                self.events.push(Event::Notice(Notice::Trust(trust)));
            }
            self.attestations.shown = Some(trust);
        }
    }

    /// Whether a text for `channel` waits to be sealed until the stored
    /// attestations load: only in channels @everyone can't view, where a
    /// pause could apply.
    pub(crate) fn awaiting_trust(&self, channel: Id) -> bool {
        !self.attestations.loaded
            && self
                .community
                .as_ref()
                .is_some_and(|c| !c.everyone_may_view(channel))
    }

    /// Texts held for the stored attestations go (or fail) now.
    fn trust_loaded(&mut self) {
        self.attestations.loaded = true;
        let queued: Vec<Id> = self
            .channels
            .iter()
            .filter(|(_, ch)| !ch.outbox.is_empty())
            .map(|(&id, _)| id)
            .collect();
        for channel in queued {
            self.sync_channel(channel);
        }
    }

    /// Whether sending in `channel` waits for a moderator. Not before the
    /// stored attestations have loaded: a text queued meanwhile is checked
    /// when it is sealed.
    pub(crate) fn paused_for_moderator(&self, channel: Id) -> bool {
        if !self.attestations.loaded {
            return false;
        }
        match (self.trust(), &self.community) {
            (Some(trust), Some(c)) => gossip::sending_paused(c, channel, trust),
            _ => false,
        }
    }

    /// When the trust could next change or an attestation is due (ms).
    pub(crate) fn trust_wakeup(&self) -> Option<u64> {
        let c = self.community.as_ref()?;
        if !self.member {
            return None;
        }
        let joined = c.members.get(&self.identity())?.joined_at;
        let heard = self.attestations.heard();
        let since = moderator_last_seen(c, &self.log, &heard, &self.identity(), self.now)
            .unwrap_or(joined)
            .max(joined);
        let change = [WARN_AFTER_SECONDS, PAUSE_AFTER_SECONDS]
            .into_iter()
            .map(|after| (since + after + 1) * 1000)
            .find(|&at| at > self.now_ms);
        let attest = self.attestations.attested_ms.map(|at| at + ATTEST_EVERY_MS);
        let load = self
            .attestations
            .due_ms
            .filter(|_| !self.attestations.loaded);
        let counts = |a: &Attested| {
            let from = a.created_at.saturating_sub(ATTESTED_AHEAD_SECONDS);
            from.saturating_mul(1000)
        };
        let early = self.attestations.early.values().map(counts).min();
        change
            .into_iter()
            .chain(attest)
            .chain(self.statuses_undecided_until())
            .chain(load)
            .chain(early)
            .min()
    }
}
