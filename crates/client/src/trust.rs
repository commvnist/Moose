//! How far to trust the community's log, from moderators' attestations.
//!
//! Each member signs, at most hourly while online, an attestation of the
//! log head it holds; the server keeps each member's latest. A server that
//! hides a kick from some members must also hide every moderator's
//! attestation from them, so a member that hears from no moderator for a
//! day is warned, and after a week sending pauses in channels @everyone
//! can't view, where a hidden kick would let a removed member read.

use std::collections::BTreeMap;

use comvoip_core::community::{Attested, Id, sign_attestation, verify_attestation};
use comvoip_core::gossip::{
    self, PAUSE_AFTER_SECONDS, Trust, WARN_AFTER_SECONDS, moderator_last_seen,
};
use comvoip_core::keys::PublicKey;
use comvoip_proto::v1::{self as pb, Signed, client_frame::Request};

use crate::{Engine, Event, Notice, Pending};

/// How often this member attests while online (ms).
const ATTEST_EVERY_MS: u64 = 60 * 60 * 1000;

/// Attestation state of one connection.
#[derive(Debug, Default)]
pub(crate) struct Attestations {
    /// Each member's newest verified attestation, by identity.
    latest: BTreeMap<PublicKey, Attested>,
    /// When this member last attested on this connection (ms).
    attested_ms: Option<u64>,
    /// The stored attestations were asked for on this connection.
    fetched: bool,
    /// Their answer came (or failed): trust is shown only from then, so a
    /// reconnect doesn't flash a warning the stored ones would clear.
    loaded: bool,
    /// The trust last shown.
    shown: Option<Trust>,
}

impl Attestations {
    /// What a new connection starts from: attestations already heard stay.
    pub(crate) fn reconnected(&mut self) {
        self.attested_ms = None;
        self.fetched = false;
        self.loaded = false;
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
            self.request(
                Pending::Attestations,
                Request::GetAttestations(pb::GetAttestations {}),
            );
        }
        let due = self
            .attestations
            .attested_ms
            .is_none_or(|at| self.now_ms >= at + ATTEST_EVERY_MS);
        if let (true, Some(c)) = (due, &self.community) {
            self.attestations.attested_ms = Some(self.now_ms);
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

    /// The server kept this member's attestation.
    pub(crate) fn attested(&mut self, signed: &Signed) {
        let me = self.identity();
        self.heard_attestation(me, signed);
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
        let newer = self
            .attestations
            .latest
            .get(&signer)
            .is_none_or(|old| old.created_at < a.created_at);
        if newer {
            self.attestations.latest.insert(signer, a);
        }
        self.update_trust();
    }

    /// The server couldn't give the stored attestations: trust is judged
    /// from those heard so far.
    pub(crate) fn attestations_failed(&mut self) {
        self.attestations.loaded = true;
        self.update_trust();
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
        self.attestations.loaded = true;
        self.update_trust();
    }

    /// The trust the log has now, if this device is a member.
    pub(crate) fn trust(&self) -> Option<Trust> {
        let (c, true) = (self.community.as_ref()?, self.member) else {
            return None;
        };
        let joined = c.members.get(&self.identity())?.joined_at;
        let heard: Vec<_> = self
            .attestations
            .latest
            .iter()
            .map(|(k, a)| (*k, a.clone()))
            .collect();
        let last = moderator_last_seen(c, &self.log, &heard);
        Some(gossip::trust(self.now, last, joined))
    }

    /// Shows the trust when it changes.
    pub(crate) fn update_trust(&mut self) {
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

    /// Whether sending in `channel` waits for a moderator.
    pub(crate) fn paused_for_moderator(&self, channel: Id) -> bool {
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
        let heard: Vec<_> = self
            .attestations
            .latest
            .iter()
            .map(|(k, a)| (*k, a.clone()))
            .collect();
        let since = moderator_last_seen(c, &self.log, &heard)
            .unwrap_or(joined)
            .max(joined);
        let change = [WARN_AFTER_SECONDS, PAUSE_AFTER_SECONDS]
            .into_iter()
            .map(|after| (since + after + 1) * 1000)
            .find(|&at| at > self.now_ms);
        let attest = self.attestations.attested_ms.map(|at| at + ATTEST_EVERY_MS);
        change.into_iter().chain(attest).min()
    }
}
