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
//! than hidden, so the person is asked. [`crate::Engine::stop_while_away`]
//! never sends instead.

use std::collections::{BTreeMap, BTreeSet};

use moose_core::community::{Attested, Community, Id, sign_attestation, verify_attestation};
use moose_core::gossip::{
    self, ATTESTED_AHEAD_SECONDS, PAUSE_AFTER_SECONDS, Trust, WARN_AFTER_SECONDS,
    moderator_last_seen,
};
use moose_core::keys::PublicKey;
use moose_proto::v1::{self as pb, Signed, client_frame::Request};

use crate::out::Out;
use crate::{Event, Keep, Notice, Outgoing, Pending, Queued, Whose};

use super::{Around, History, Waiting};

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
    /// be warned before ([`crate::Engine::stop_while_away`]).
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
    /// Each member's newest one by a device the log doesn't list yet, naming a
    /// head further on: kept until the log comes to list it.
    unlisted: BTreeMap<PublicKey, Attested>,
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
    /// The app was told to look at [`crate::Engine::awaits_server`].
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

    /// Counts each early one whose time has come and each whose device its member
    /// has by now, and drops those by a device that is no longer its member's.
    fn settle(&mut self, whose: Whose<'_>, now: u64) {
        let listed = |who: &PublicKey, a: &Attested| whose.lists(who, &a.device);
        self.latest.retain(|who, a| listed(who, a));
        self.early.retain(|who, a| listed(who, a));
        let known: Vec<_> = (self.unlisted)
            .extract_if(.., |who, a| listed(who, a))
            .collect();
        for (signer, a) in known {
            self.take(signer, a, now);
        }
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

/// An attestation may be due: what [`History::attest`] goes on from.
pub(crate) struct Attesting(());

impl History {
    /// Once the log is caught up: fetch the stored attestations. Where this
    /// answers, trust is loaded if it can be, and then [`History::attest`]
    /// follows.
    #[must_use]
    pub(crate) fn ask_if_due(&mut self, around: &Around<'_>, out: &mut Out) -> Option<Attesting> {
        let now_ms = around.clock.now_ms;
        if !around.session.member() || !around.session.signed_in() {
            return None;
        }
        if !self.attestations.fetched {
            self.attestations.fetched = true;
            self.attestations.due_ms = Some(now_ms + LOAD_WAIT_MS);
            self.ask_who_was_seen(out);
        } else if self.attestations.again_ms.is_some_and(|at| now_ms >= at) {
            self.ask_who_was_seen(out);
        }
        if !self.attestations.loaded && self.attestations.due_ms.is_some_and(|due| now_ms >= due) {
            self.attestations.loaded = true;
        }
        Some(Attesting(()))
    }

    /// Attests if due; `offline` is whether this member appears offline, as
    /// far as that is known.
    pub(crate) fn attest(
        &mut self,
        Attesting(()): Attesting,
        around: &Around<'_>,
        out: &mut Out,
        offline: Option<bool>,
    ) {
        if !around.listed() {
            // What it says counts for nobody yet.
            return;
        }
        let now_ms = around.clock.now_ms;
        let due = self
            .attestations
            .attested_ms
            .is_none_or(|at| now_ms >= at + ATTEST_EVERY_MS);
        // One who appears offline is told of by this alone: not before it is
        // known that they don't, and then only as the log needs it.
        let stored = self.attestations.stored_done;
        let speaks = due
            && match offline {
                None => false,
                Some(true) => stored && self.needed_though_hidden(around),
                Some(false) => true,
            };
        if due && !speaks && offline == Some(true) && stored {
            // Looked at again in an hour.
            self.attestations.attested_ms = Some(now_ms);
        }
        if speaks {
            let signed = around
                .community()
                .map(|c| sign_attestation(around.signer, c, around.clock.now));
            if let Some(signed) = signed {
                self.attestations.attested_ms = Some(now_ms);
                out.ask(
                    Pending::Attest(signed.clone()),
                    Request::Attest(pb::Attest {
                        attestation: Some(signed),
                    }),
                );
            }
        }
    }

    fn ask_who_was_seen(&mut self, out: &mut Out) {
        self.attestations.again_ms = None;
        out.ask(
            Pending::Attestations,
            Request::GetAttestations(pb::GetAttestations {}),
        );
    }

    /// The clock moved on by `passed` ms since the last look. After a sleep
    /// nobody is taken for unseen before the server has answered anew.
    pub(crate) fn time_passed(&mut self, around: &Around<'_>, out: &mut Out, passed: u64) {
        if passed < SLEPT_MS || !around.session.signed_in() || !self.attestations.answered {
            return;
        }
        let Some(trust) = self.trust(around).filter(|t| *t != Trust::Fine) else {
            return;
        };
        let changed = self.attestations.shown.unwrap_or(Trust::Fine) != trust;
        if !changed && trust != Trust::Paused {
            return;
        }
        let asking = around
            .outbox
            .channels()
            .filter(|&channel| !changed && self.holds_own(around, channel));
        let asking = asking.collect();
        let now_ms = around.clock.now_ms;
        let a = &mut self.attestations;
        a.asking = asking;
        (a.answered, a.stored_done) = (false, false);
        (a.since_ms, a.told_slow) = (Some(now_ms), false);
        if changed {
            a.loaded = false;
            a.due_ms = Some(now_ms + LOAD_WAIT_MS);
        }
        self.ask_who_was_seen(out);
    }

    /// Whether nobody in charge said lately what the log holds, so that
    /// this member, who is, says it though they appear offline.
    fn needed_though_hidden(&self, around: &Around<'_>) -> bool {
        let Some(c) = around.community() else {
            return false;
        };
        let me = around.me;
        let now = around.clock.now;
        let lately = |at: u64| now < at.saturating_add(HIDDEN_EVERY_SECONDS);
        let heard = self.attestations.heard();
        let own = heard.iter().find(|(k, _)| *k == me);
        c.base_permissions(&me).intersects(gossip::MODERATION)
            && !own.is_some_and(|(_, a)| lately(a.created_at))
            && !moderator_last_seen(c, &around.replay.log, &heard, &me, now).is_some_and(lately)
    }

    /// Whether the stored attestations have come now, and the entries they
    /// name: trust is loaded then, and what was held until it goes. Said once.
    pub(crate) fn answered_now(&mut self) -> Waiting {
        let a = &self.attestations;
        if a.answered || !a.stored_done || self.fetching_entries {
            return Waiting::Stays;
        }
        self.attestations.answered = true;
        self.attestations.asking.clear();
        self.attestations.again_ms = None;
        self.attestations.loaded = true;
        Waiting::GoesNow
    }

    /// Has the app look again where it was told that the server is awaited.
    pub(crate) fn tell_if_was_slow(&self, out: &mut Out) {
        if self.attestations.told_slow {
            out.tell(Event::CommunityChanged);
        }
    }

    /// Signed in.
    pub(crate) fn asking_begins(&mut self, now_ms: u64) {
        self.attestations.since_ms = Some(now_ms);
    }

    /// Has the app look at [`crate::Engine::awaits_server`] once that has taken
    /// long enough to be shown.
    pub(crate) fn asking_tick(&mut self, out: &mut Out) {
        if !self.attestations.told_slow && self.asks_long(out.clock.now_ms) {
            self.attestations.told_slow = true;
            out.tell(Event::CommunityChanged);
        }
    }

    fn asks_long(&self, now_ms: u64) -> bool {
        let a = &self.attestations;
        !a.answered
            && a.since_ms
                .is_some_and(|since| now_ms >= since + ASKING_SHOWS_MS)
    }

    /// Whether something this person wrote in `channel` waits, and has for a
    /// while, for the server to say who was seen: nothing else tells them
    /// why it isn't sent.
    pub(crate) fn awaits_server(&self, around: &Around<'_>, channel: Id) -> bool {
        self.asks_long(around.clock.now_ms)
            && own_texts(around, channel).any(|t| self.awaits(around, channel, t))
    }

    fn awaits(&self, around: &Around<'_>, channel: Id, text: &Queued) -> bool {
        self.awaiting_trust(around, channel) && !around.outbox.says_nothing(channel, text)
    }

    /// Whether the text of `send_id` is one [`crate::Engine::awaits_server`]
    /// has wait, which the person may take back.
    pub(crate) fn may_take_back(&self, around: &Around<'_>, send_id: &[u8; 16]) -> bool {
        around.outbox.channels().any(|channel| {
            own_texts(around, channel)
                .any(|t| t.send_id == *send_id && self.awaits(around, channel, t))
        })
    }

    /// An attestation from the server, stored or just made.
    pub(crate) fn heard_attestation(
        &mut self,
        around: &Around<'_>,
        out: &mut Out,
        signer: PublicKey,
        signed: &Signed,
    ) -> Waiting {
        let Some(c) = around.community() else {
            return Waiting::Stays;
        };
        let Ok(a) = verify_attestation(c, &signer, signed) else {
            return Waiting::Stays;
        };
        let ahead = a.head_sequence > c.head_sequence;
        if ahead {
            // The server holds that head; it counts once replayed.
            self.fetch(Some(c), out);
        }
        let now = around.clock.now;
        if around.whose().lists(&signer, &a.device) {
            self.attestations.settle(around.whose(), now);
            self.attestations.take(signer, a, now);
        } else if ahead {
            self.attestations.unlisted.insert(signer, a);
        }
        self.update_trust(around, out)
    }

    /// The server couldn't give the stored attestations, or the entries they
    /// name: who was seen isn't known, and it is asked again.
    pub(crate) fn attestations_failed(&mut self, now_ms: u64) {
        let a = &mut self.attestations;
        if a.answered || !a.fetched {
            return;
        }
        let wait = AGAIN_MS.saturating_mul(1 << a.failures.min(16));
        a.failures += 1;
        a.stored_done = false;
        a.again_ms = Some(now_ms + wait.min(AGAIN_MOST_MS));
    }

    /// Every stored attestation has been taken in.
    pub(crate) fn stored_all_in(&mut self) {
        self.attestations.stored_done = true;
    }

    /// The trust the log has now, if this device is a member.
    fn trust(&self, around: &Around<'_>) -> Option<Trust> {
        let c = around.community()?;
        if !around.session.member() {
            return None;
        }
        let joined = c.members.get(&around.me)?.joined_at;
        Some(gossip::trust(
            c.kind,
            around.clock.now,
            self.last_seen(around, c),
            joined,
        ))
    }

    /// When the owner, or two others in charge, were last seen. The owner is
    /// there while they use the app, whatever became of their attestation. A
    /// moderator's own presence tells them nothing: the change kept from them
    /// may be about the one other who was seen.
    fn last_seen(&self, around: &Around<'_>, c: &Community) -> Option<u64> {
        let me = around.me;
        if c.acts_as_owner(&me) {
            return Some(around.clock.now);
        }
        let heard = self.attestations.heard();
        moderator_last_seen(c, &around.replay.log, &heard, &me, around.clock.now)
    }

    #[cfg(test)]
    pub(crate) fn attestations_loaded(&self) -> bool {
        self.attestations.loaded
    }

    /// Shows the trust when it changes.
    pub(crate) fn update_trust(&mut self, around: &Around<'_>, out: &mut Out) -> Waiting {
        if around.community().is_some() {
            self.attestations.settle(around.whose(), around.clock.now);
        }
        if !self.attestations.loaded {
            return Waiting::Stays;
        }
        let Some(trust) = self.trust(around) else {
            return Waiting::Stays;
        };
        if self.attestations.shown != Some(trust) {
            // A community trusted from the start says nothing.
            if self.attestations.shown.is_some() || trust != Trust::Fine {
                out.tell(Event::Notice(Notice::Trust(trust)));
            }
            let paused = self.attestations.shown == Some(Trust::Paused);
            self.attestations.shown = Some(trust);
            if trust != Trust::Paused && !self.away.by_channel.is_empty() {
                self.away.by_channel.clear();
                out.keep(Keep::State);
            }
            if paused {
                return Waiting::GoesNow;
            }
        }
        Waiting::Stays
    }

    /// Whether a text for `channel` waits to be sealed until the stored
    /// attestations load: only where a pause could apply. The owner's waits
    /// only until the log says that they still are.
    pub(crate) fn awaiting_trust(&self, around: &Around<'_>, channel: Id) -> bool {
        let Some(c) = around.community() else {
            return false;
        };
        let owner = self.attestations.fetched && c.acts_as_owner(&around.me);
        !self.attestations.answered && !owner && gossip::may_pause(c, channel)
    }

    /// Whether what is written in `channel` waits for the person or for
    /// somebody in charge. Not before the stored attestations have loaded: a
    /// text queued meanwhile is checked when it is sealed.
    pub(crate) fn waits_for_owner(&self, around: &Around<'_>, channel: Id) -> bool {
        if !self.attestations.answered && !self.attestations.asking.contains(&channel) {
            return false;
        }
        let Some(c) = around.community() else {
            return false;
        };
        // Asked first, as who was seen takes going through all they attested.
        if !gossip::may_pause(c, channel) {
            return false;
        }
        let Some(trust) = self.trust(around) else {
            return false;
        };
        if !gossip::sending_paused(c, channel, trust) {
            return false;
        }
        let since = self.in_charge_seen(around);
        let now = around.clock.now;
        let sends = |a: &Answer| since.is_some_and(|since| a.sends(since, now));
        self.away.never
            || (gossip::others_read(c, channel, &around.me, now)
                && !self.away.by_channel.get(&channel).is_some_and(sends))
    }

    /// Why what is written in `channel` waits for somebody in charge, if it
    /// does.
    pub(crate) fn owner_away(&self, around: &Around<'_>, channel: Id) -> Option<Away> {
        if !self.waits_for_owner(around, channel) {
            return None;
        }
        let since = self.in_charge_seen(around)?;
        let answer = self.away.by_channel.get(&channel);
        Some(Away {
            since,
            waits: answer.is_some_and(|a| !a.send && since <= a.since),
            holds: self.holds_own(around, channel),
            asks: !self.away.never,
        })
    }

    /// Whether something waits in `channel` that the person wrote.
    fn holds_own(&self, around: &Around<'_>, channel: Id) -> bool {
        let mut queued = around.outbox.in_channel(channel);
        let own = |o: &Outgoing| matches!(o, Outgoing::Text(_));
        let opening = around.groups.opening(channel).is_some();
        let away = self.waits_for_owner(around, channel);
        queued.any(|o| {
            own(o)
                && crate::history::text_waits_for_person(
                    o,
                    opening,
                    away,
                    matches!(o, Outgoing::Text(text) if around.outbox.says_nothing(channel, text)),
                )
        })
    }

    /// The person's answer in `channel`, where [`crate::Engine::owner_away`] asked
    /// with this `since`: to send what waits there, and what they write next,
    /// or to have it wait. It stands until somebody in charge is seen; to
    /// send, for a week at most. `asked` is what was asked before the time the
    /// answer came at was taken in: time alone may have it looked into anew.
    pub(crate) fn answer_away(
        &mut self,
        around: &Around<'_>,
        out: &mut Out,
        asked: Option<Away>,
        channel: Id,
        since: u64,
        send: bool,
    ) -> Waiting {
        if asked.is_none_or(|a| a.since != since || !a.asks) {
            return Waiting::Stays;
        }
        let at = around.clock.now;
        (self.away.by_channel).insert(channel, Answer { since, send, at });
        out.keep(Keep::State);
        out.tell(Event::CommunityChanged);
        Waiting::GoesNow
    }

    /// Whether nothing is sent, and nobody asked, while the owner or two
    /// moderators haven't been seen for a week. Not kept: the app says so
    /// each time it opens the engine, and when the person changes it.
    pub(crate) fn stop_while_away(&mut self, out: &mut Out, never: bool) -> Waiting {
        if self.away.never == never {
            return Waiting::Stays;
        }
        self.away.never = never;
        out.tell(Event::CommunityChanged);
        Waiting::GoesNow
    }

    /// What is known of who is in charge; nothing before the stored
    /// attestations have loaded.
    pub(crate) fn in_charge(&self, around: &Around<'_>) -> Option<InCharge> {
        let c = around.community()?;
        Some(InCharge {
            trust: self.trust(around).filter(|_| self.attestations.loaded)?,
            since: self.in_charge_seen(around)?,
            moderators: gossip::other_moderators(c, &around.me),
            strict: self.away.never,
        })
    }

    /// When the owner or two others in charge were last seen, as far as this
    /// member could have heard: not before they joined.
    fn in_charge_seen(&self, around: &Around<'_>) -> Option<u64> {
        let c = around.community()?;
        let joined = c.members.get(&around.me)?.joined_at;
        Some(self.last_seen(around, c).unwrap_or(joined).max(joined))
    }

    /// When the trust could next change or an attestation is due (ms).
    /// `offline` is whether this member appears offline, as far as that is
    /// known, and `undecided_until` when the app is no longer waited for.
    pub(crate) fn trust_wakeup(
        &self,
        around: &Around<'_>,
        offline: Option<bool>,
        undecided_until: Option<u64>,
    ) -> Option<u64> {
        if !around.session.member() {
            return None;
        }
        let since = self.in_charge_seen(around)?;
        let now_ms = around.clock.now_ms;
        let change = [WARN_AFTER_SECONDS, PAUSE_AFTER_SECONDS]
            .into_iter()
            .map(|after| around.clock.waits_until((since + after + 1) * 1000))
            .find(|&at| at > now_ms);
        let attest = match self.attestations.attested_ms {
            _ if !around.listed() => None,
            Some(at) => Some(at + ATTEST_EVERY_MS),
            // It waited for the app to say whether this member appears
            // offline, and that is known now.
            None => match offline {
                Some(true) if !self.attestations.stored_done => None,
                known => known.filter(|_| self.attestations.fetched).map(|_| now_ms),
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
            around.clock.waits_until(from.saturating_mul(1000))
        };
        let early = self.attestations.early.values().map(counts).min();
        change
            .into_iter()
            .chain(attest)
            .chain(undecided_until)
            .chain(load)
            .chain(asking)
            .chain(self.attestations.again_ms)
            .chain(early)
            .min()
    }
}

/// The texts this device wrote in `channel`, queued there.
fn own_texts<'a>(around: &Around<'a>, channel: Id) -> impl Iterator<Item = &'a Queued> + use<'a> {
    let queued = around.outbox.in_channel(channel);
    queued.filter_map(|o| match o {
        Outgoing::Text(t) if t.deletes.is_empty() => Some(t),
        _ => None,
    })
}

#[cfg(test)]
mod tests {
    use moose_core::keys::SigningKey;

    use super::*;
    use crate::accounts::Accounts;
    use crate::names::names_keys::Read;
    use crate::signing::steps_for;

    /// Each counts while the log lists the device that signed it.
    #[test]
    fn an_attestation_counts_only_while_the_log_lists_its_device() {
        let mut r = Read::owned();
        let mut me = r.owner_key();
        let phone = SigningKey::generate();
        let now = r.e.now();
        let signed = sign_attestation(me.by(&phone), r.log(), now);
        let attested = verify_attestation(r.log(), &me.id(), &signed).unwrap();
        let accounts = Accounts::default();
        fn whose<'a>(r: &'a Read, accounts: &'a Accounts) -> Whose<'a> {
            let log = Some(r.log());
            Whose { log, accounts }
        }
        let mut heard = Attestations::default();
        heard.unlisted.insert(me.id(), attested);
        heard.settle(whose(&r, &accounts), now);
        assert!(heard.heard().is_empty(), "the log doesn't list it yet");

        me.let_in(&phone);
        r.write(&me, steps_for(r.log(), &me), None);
        heard.settle(whose(&r, &accounts), now);
        assert_eq!(heard.heard().len(), 1);

        me.remove(&phone.public());
        r.write(&me, steps_for(r.log(), &me), None);
        heard.settle(whose(&r, &accounts), now);
        assert!(heard.heard().is_empty(), "the phone left the account");
        assert!(heard.unlisted.is_empty() && heard.early.is_empty());
    }
}
