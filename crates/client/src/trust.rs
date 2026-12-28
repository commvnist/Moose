//! How far to trust the community's log, from moderators' attestations.
//!
//! Each member signs, at most hourly while online, an attestation of the
//! log head it holds; the server keeps each member's latest. A server that
//! hides a kick from some members must also hide every moderator's
//! attestation from them, so a member that hears from neither the owner nor
//! two other moderators for a day is told, and after a week what they write
//! in channels @everyone can't view, where a hidden kick would let a removed
//! member read, waits: until they say to send it anyway, or until the owner
//! or two moderators are seen. An absent owner is far more often on holiday
//! than hidden, so the person is asked. [`Engine::stop_while_away`] never
//! sends instead.

use std::collections::{BTreeMap, BTreeSet};

use moose_core::community::{Attested, Community, Id, sign_attestation, verify_attestation};
use moose_core::gossip::{
    self, ATTESTED_AHEAD_SECONDS, PAUSE_AFTER_SECONDS, Trust, WARN_AFTER_SECONDS,
    moderator_last_seen,
};
use moose_core::keys::PublicKey;
use moose_proto::v1::{self as pb, Signed, client_frame::Request};

use crate::{Engine, Event, Notice, Outgoing, Pending, Queued};

/// How often this member attests while online (ms).
const ATTEST_EVERY_MS: u64 = 60 * 60 * 1000;
/// How often one in charge who appears offline does, where nobody else in
/// charge did meanwhile.
const HIDDEN_EVERY_SECONDS: u64 = 20 * 60 * 60;
/// How long the stored attestations and this connection's own may take
/// (ms); past this, trust is shown as those heard say, so a server that
/// never answers can't keep the warning from showing. What is written in
/// private channels goes on waiting, and the person isn't asked: nobody
/// knows yet whom the server saw.
const LOAD_WAIT_MS: u64 = 60_000;
/// How long after the server failed to give the stored attestations it is
/// asked again (ms), doubled each time up to the most.
const AGAIN_MS: u64 = 1_000;
const AGAIN_MOST_MS: u64 = 60_000;
/// A device whose clock moved on this far between two looks may have slept
/// (ms): its connection may be dead without its knowing, and somebody seen
/// meanwhile.
const SLEPT_MS: u64 = 60_000;
/// How long a text of this person's may wait for those answers before the
/// app says so (ms).
const ASKING_SHOWS_MS: u64 = 10_000;

/// What is written in a channel waits, as nobody in charge was seen for a
/// week.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Away {
    /// When the owner or two others in charge had last been seen, or this
    /// member joined (Unix seconds).
    pub since: u64,
    /// The person chose to wait for them.
    pub waits: bool,
    /// Something this person wrote waits now: until then nobody is asked.
    pub holds: bool,
    /// The person may send anyway.
    pub asks: bool,
}

/// What this device knows of who is in charge, as the app shows it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct InCharge {
    /// How far the log is trusted for it.
    pub trust: Trust,
    /// When the owner or two others in charge were last seen, or this member
    /// joined (Unix seconds).
    pub since: u64,
    /// How many others could stand in for the owner, two of them together.
    pub moderators: usize,
    /// The person chose never to send while none was seen for a week, and to
    /// be warned before ([`Engine::stop_while_away`]).
    pub strict: bool,
}

/// What the person chose in one channel: it stands while nobody in charge is
/// seen later than `since`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Answer {
    since: u64,
    send: bool,
    /// When they did (Unix seconds).
    at: u64,
}

impl Answer {
    /// Whether it still lets texts go: for a week, so that a removal the
    /// server hides is asked about again.
    fn sends(&self, since: u64, now: u64) -> bool {
        self.send
            && since <= self.since
            && self.at <= now.saturating_add(ATTESTED_AHEAD_SECONDS)
            && now < self.at.saturating_add(PAUSE_AFTER_SECONDS)
    }
}

/// The person's choices about sending while nobody in charge is seen.
#[derive(Debug, Default)]
pub(crate) struct AwayAnswers {
    by_channel: BTreeMap<Id, Answer>,
    /// Nothing is sent meanwhile, whoever reads there.
    pub(crate) never: bool,
    /// What the clock last said in this run (Unix seconds).
    clock: Option<u64>,
}

impl AwayAnswers {
    pub(crate) fn restored(state: &pb::ClientState) -> Self {
        let answers = state.away_answers.iter();
        let answers = answers.map(|a| {
            let (since, send, at) = (a.since, a.send, a.at);
            (a.channel, Answer { since, send, at })
        });
        Self {
            by_channel: answers.collect(),
            never: false,
            clock: None,
        }
    }

    /// Built anew, it is as strict as `before` was.
    pub(crate) fn goes_on_as(&mut self, before: &Self) {
        self.never = before.never;
    }

    /// The clock says `now`: what was answered before it was set back stands,
    /// for a week from now at most. One an earlier run left dated ahead has
    /// the person asked anew ([`Answer::sends`]).
    pub(crate) fn not_after(&mut self, now: u64) {
        if self.clock.replace(now).is_some_and(|before| now < before) {
            for answer in self.by_channel.values_mut() {
                answer.at = answer.at.min(now);
            }
        }
    }

    pub(crate) fn save(&self, state: &mut pb::ClientState) {
        let answers = self.by_channel.iter();
        let answers = answers.map(|(&channel, a)| pb::AwayAnswer {
            channel,
            since: a.since,
            send: a.send,
            at: a.at,
        });
        state.away_answers = answers.collect();
    }
}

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
    /// The stored attestations' answer came.
    stored_done: bool,
    /// How often the server failed to give them or the entries they name,
    /// and when it is asked again (ms).
    failures: u32,
    again_ms: Option<u64>,
    /// Where the person was being asked as they were asked for anew: that
    /// goes on meanwhile.
    asking: BTreeSet<Id>,
    /// That, and the log was read to its end: only from then is it known
    /// who was seen, and what is written in private channels goes, or waits
    /// for the person.
    answered: bool,
    /// That, or `due_ms` passed: trust is shown only from then, so a
    /// reconnect doesn't flash a warning that the stored attestations, or a
    /// returning moderator's own, would clear.
    loaded: bool,
    /// When this connection signed in, or they were last asked for anew (ms).
    since_ms: Option<u64>,
    /// The app was told to look at [`Engine::awaits_server`].
    told_slow: bool,
    /// The trust last shown.
    shown: Option<Trust>,
}

impl Attestations {
    /// What a new connection starts from: attestations already heard stay.
    pub(crate) fn reconnected(&mut self) {
        self.since_ms = None;
        self.told_slow = false;
        self.attested_ms = None;
        self.fetched = false;
        self.due_ms = None;
        self.stored_done = false;
        self.failures = 0;
        self.again_ms = None;
        self.asking.clear();
        self.answered = false;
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
            self.ask_who_was_seen();
        } else if self
            .attestations
            .again_ms
            .is_some_and(|at| self.now_ms >= at)
        {
            self.ask_who_was_seen();
        }
        if !self.attestations.loaded
            && self
                .attestations
                .due_ms
                .is_some_and(|due| self.now_ms >= due)
        {
            self.attestations.loaded = true;
        }
        self.load_if_answered();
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
        if due && !speaks && offline == Some(true) && stored {
            // Looked at again in an hour.
            self.attestations.attested_ms = Some(self.now_ms);
        }
        if let (true, Some(c)) = (speaks, &self.community) {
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

    fn ask_who_was_seen(&mut self) {
        self.attestations.again_ms = None;
        self.request(
            Pending::Attestations,
            Request::GetAttestations(pb::GetAttestations {}),
        );
    }

    /// The clock moved on by `passed` ms since the last look. After a sleep
    /// nobody is taken for unseen before the server has answered anew.
    pub(crate) fn time_passed(&mut self, passed: u64) {
        if passed < SLEPT_MS || !self.signed_in || !self.attestations.answered {
            return;
        }
        let Some(trust) = self.trust().filter(|t| *t != Trust::Fine) else {
            return;
        };
        let changed = self.attestations.shown.unwrap_or(Trust::Fine) != trust;
        if !changed && trust != Trust::Paused {
            return;
        }
        let held = self.channels.keys().copied();
        let asking = held.filter(|&channel| !changed && self.holds_own(channel));
        let asking = asking.collect();
        let a = &mut self.attestations;
        a.asking = asking;
        (a.answered, a.stored_done) = (false, false);
        (a.since_ms, a.told_slow) = (Some(self.now_ms), false);
        if changed {
            a.loaded = false;
            a.due_ms = Some(self.now_ms + LOAD_WAIT_MS);
        }
        self.ask_who_was_seen();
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
    }

    /// Trust loads as soon as the stored attestations came and the entries
    /// they name were fetched. This connection's own isn't waited for: it
    /// says nothing of who else was seen.
    pub(crate) fn load_if_answered(&mut self) {
        let a = &self.attestations;
        if a.answered || !a.stored_done || self.fetching_entries {
            return;
        }
        self.attestations.answered = true;
        self.attestations.asking.clear();
        self.attestations.again_ms = None;
        self.attestations.loaded = true;
        self.update_trust();
        // Texts held until then go, or wait for the person, now.
        self.sync_queued();
        if self.attestations.told_slow {
            self.events.push(Event::CommunityChanged);
        }
    }

    /// Signed in.
    pub(crate) fn asking_begins(&mut self) {
        self.attestations.since_ms = Some(self.now_ms);
    }

    /// Has the app look at [`Engine::awaits_server`] once that has taken
    /// long enough to be shown.
    pub(crate) fn asking_tick(&mut self) {
        if !self.attestations.told_slow && self.asks_long() {
            self.attestations.told_slow = true;
            self.events.push(Event::CommunityChanged);
        }
    }

    fn asks_long(&self) -> bool {
        let a = &self.attestations;
        !a.answered
            && a.since_ms
                .is_some_and(|since| self.now_ms >= since + ASKING_SHOWS_MS)
    }

    /// Whether something this person wrote in `channel` waits, and has for a
    /// while, for the server to say who was seen: nothing else tells them
    /// why it isn't sent.
    pub fn awaits_server(&self, channel: Id) -> bool {
        self.asks_long() && self.own_texts(channel).any(|t| self.awaits(channel, t))
    }

    fn awaits(&self, channel: Id, text: &Queued) -> bool {
        self.awaiting_trust(channel) && !self.says_nothing(channel, text)
    }

    /// Drops the text of `send_id` where [`Engine::awaits_server`] has it
    /// wait, as the person took it back: answers as
    /// [`Engine::forget_queued`].
    pub fn take_back(&mut self, send_id: &[u8; 16]) -> Option<Vec<u8>> {
        let waits = self.channels.keys().any(|&channel| {
            self.own_texts(channel)
                .any(|t| t.send_id == *send_id && self.awaits(channel, t))
        });
        waits.then(|| self.forget_queued(send_id)).flatten()
    }

    fn own_texts(&self, channel: Id) -> impl Iterator<Item = &Queued> {
        let queued = self.channels.get(&channel).into_iter();
        queued.flat_map(|ch| &ch.outbox).filter_map(|o| match o {
            Outgoing::Text(t) if t.relay.is_none() && t.deletes.is_empty() => Some(t),
            _ => None,
        })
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

    /// The server couldn't give the stored attestations, or the entries they
    /// name: who was seen isn't known, and it is asked again.
    pub(crate) fn attestations_failed(&mut self) {
        let a = &mut self.attestations;
        if a.answered || !a.fetched {
            return;
        }
        let wait = AGAIN_MS.saturating_mul(1 << a.failures.min(16));
        a.failures += 1;
        a.stored_done = false;
        a.again_ms = Some(self.now_ms + wait.min(AGAIN_MOST_MS));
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

    /// The trust the log has now, if this device is a member.
    pub(crate) fn trust(&self) -> Option<Trust> {
        let (c, true) = (self.community.as_ref()?, self.member) else {
            return None;
        };
        let joined = c.members.get(&self.identity())?.joined_at;
        Some(gossip::trust(c.kind, self.now, self.last_seen(c), joined))
    }

    /// When the owner, or two others in charge, were last seen. The owner is
    /// there while they use the app, whatever became of their attestation. A
    /// moderator's own presence tells them nothing: the change kept from them
    /// may be about the one other who was seen.
    fn last_seen(&self, c: &Community) -> Option<u64> {
        let me = self.identity();
        if c.acts_as_owner(&me) {
            return Some(self.now);
        }
        let heard = self.attestations.heard();
        moderator_last_seen(c, &self.log, &heard, &me, self.now)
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
            let paused = self.attestations.shown == Some(Trust::Paused);
            self.attestations.shown = Some(trust);
            if trust != Trust::Paused && !self.away.by_channel.is_empty() {
                self.away.by_channel.clear();
                self.keep(crate::Keep::State);
            }
            if paused {
                self.sync_queued();
            }
        }
    }

    /// Whether a text for `channel` waits to be sealed until the stored
    /// attestations load: only where a pause could apply. The owner's waits
    /// only until the log says that they still are.
    pub(crate) fn awaiting_trust(&self, channel: Id) -> bool {
        let Some(c) = &self.community else {
            return false;
        };
        let owner = self.attestations.fetched && c.acts_as_owner(&self.identity());
        !self.attestations.answered && !owner && gossip::may_pause(c, channel)
    }

    /// Has each channel with something queued send what may go now.
    fn sync_queued(&mut self) {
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

    /// Whether what is written in `channel` waits for the person or for
    /// somebody in charge. Not before the stored attestations have loaded: a
    /// text queued meanwhile is checked when it is sealed.
    pub(crate) fn waits_for_owner(&self, channel: Id) -> bool {
        if !self.attestations.answered && !self.attestations.asking.contains(&channel) {
            return false;
        }
        let Some(c) = &self.community else {
            return false;
        };
        // Asked first, as who was seen takes going through all they attested.
        if !gossip::may_pause(c, channel) {
            return false;
        }
        let Some(trust) = self.trust() else {
            return false;
        };
        if !gossip::sending_paused(c, channel, trust) {
            return false;
        }
        let since = self.in_charge_seen();
        let sends = |a: &Answer| since.is_some_and(|since| a.sends(since, self.now));
        self.away.never
            || (gossip::others_read(c, channel, &self.identity(), self.now)
                && !self.away.by_channel.get(&channel).is_some_and(sends))
    }

    /// Why what is written in `channel` waits for somebody in charge, if it
    /// does.
    pub fn owner_away(&self, channel: Id) -> Option<Away> {
        if !self.waits_for_owner(channel) {
            return None;
        }
        let since = self.in_charge_seen()?;
        let answer = self.away.by_channel.get(&channel);
        Some(Away {
            since,
            waits: answer.is_some_and(|a| !a.send && since <= a.since),
            holds: self.holds_own(channel),
            asks: !self.away.never,
        })
    }

    /// Whether something waits in `channel` that the person wrote; a webhook's
    /// post this device passes on isn't theirs.
    fn holds_own(&self, channel: Id) -> bool {
        let queued = self.channels.get(&channel).into_iter();
        let own = |o: &Outgoing| matches!(o, Outgoing::Text(t) if t.relay.is_none());
        queued
            .flat_map(|ch| &ch.outbox)
            .any(|o| own(o) && self.waits_for_person(channel, o))
    }

    /// The person's answer in `channel`, where [`Engine::owner_away`] asked
    /// with this `since`: to send what waits there, and what they write next,
    /// or to have it wait. It stands until somebody in charge is seen; to
    /// send, for a week at most.
    pub fn answer_away(&mut self, channel: Id, since: u64, send: bool, now_ms: u64) {
        // As it was asked: time alone may have it looked into anew.
        let asked = self.owner_away(channel);
        self.set_time(now_ms);
        self.news();
        if asked.is_none_or(|a| a.since != since || !a.asks) {
            return;
        }
        let at = self.now;
        (self.away.by_channel).insert(channel, Answer { since, send, at });
        self.keep(crate::Keep::State);
        self.events.push(Event::CommunityChanged);
        self.sync_channel(channel);
        self.pump();
    }

    /// Whether nothing is sent, and nobody asked, while the owner or two
    /// moderators haven't been seen for a week. Not kept: the app says so
    /// each time it opens the engine, and when the person changes it.
    pub fn stop_while_away(&mut self, never: bool) {
        if self.away.never == never {
            return;
        }
        self.away.never = never;
        self.events.push(Event::CommunityChanged);
        self.sync_queued();
        self.pump();
    }

    /// What is known of who is in charge; nothing before the stored
    /// attestations have loaded.
    pub fn in_charge(&self) -> Option<InCharge> {
        let c = self.community.as_ref()?;
        Some(InCharge {
            trust: self.trust().filter(|_| self.attestations.loaded)?,
            since: self.in_charge_seen()?,
            moderators: gossip::other_moderators(c, &self.identity()),
            strict: self.away.never,
        })
    }

    /// When the owner or two others in charge were last seen, as far as this
    /// member could have heard: not before they joined.
    fn in_charge_seen(&self) -> Option<u64> {
        let c = self.community.as_ref()?;
        let joined = c.members.get(&self.identity())?.joined_at;
        Some(self.last_seen(c).unwrap_or(joined).max(joined))
    }

    /// When the trust could next change or an attestation is due (ms).
    pub(crate) fn trust_wakeup(&self) -> Option<u64> {
        if !self.member {
            return None;
        }
        let since = self.in_charge_seen()?;
        let change = [WARN_AFTER_SECONDS, PAUSE_AFTER_SECONDS]
            .into_iter()
            .map(|after| self.waits_until((since + after + 1) * 1000))
            .find(|&at| at > self.now_ms);
        let attest = match self.attestations.attested_ms {
            Some(at) => Some(at + ATTEST_EVERY_MS),
            // It waited for the app to say whether this member appears
            // offline, and that is known now.
            None => match self.appears_offline() {
                Some(true) if !self.attestations.stored_done => None,
                known => known
                    .filter(|_| self.attestations.fetched)
                    .map(|_| self.now_ms),
            },
        };
        let load = self
            .attestations
            .due_ms
            .filter(|_| !self.attestations.loaded);
        let asking = self
            .attestations
            .since_ms
            .map(|since| since + ASKING_SHOWS_MS)
            .filter(|_| !self.attestations.answered && !self.attestations.told_slow);
        let counts = |a: &Attested| {
            let from = a.created_at.saturating_sub(ATTESTED_AHEAD_SECONDS);
            self.waits_until(from.saturating_mul(1000))
        };
        let early = self.attestations.early.values().map(counts).min();
        change
            .into_iter()
            .chain(attest)
            .chain(self.statuses_undecided_until())
            .chain(load)
            .chain(asking)
            .chain(self.attestations.again_ms)
            .chain(early)
            .min()
    }
}
