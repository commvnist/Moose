//! The person's changes: signed and submitted, and until the server has
//! answered for them, what the requests are given to decide by and what they
//! leave to be done.

use crate::requests::unanswered::{Around, ForGood, Settled};
use crate::*;
use moose_core::community::MAX_SIGNED_SECONDS;

impl Engine {
    /// Signs `change` as this member and submits it once the changes
    /// queued before it land. A change the log's rules refuse at the
    /// current head gets [`Event::Failed`] at once, saying why, as does
    /// any change while reading a replica; one the server refuses later
    /// gets it then.
    /// Returns whether the change was queued.
    pub fn change(&mut self, change: Change, now_ms: u64) -> bool {
        self.queue_change(change, None, now_ms, false)
    }

    /// As [`Engine::change`], of a moderator's deletion of the message with
    /// ref `of`: should the server fail before it is made, its number may be
    /// another message's at the next.
    pub fn delete_as_moderator(
        &mut self,
        channel: Id,
        id: u64,
        of: Option<[u8; 16]>,
        now_ms: u64,
    ) -> bool {
        let change = Change::DeleteMessage(pb::DeleteMessage {
            channel,
            message_id: id.to_be_bytes().to_vec(),
        });
        self.queue_change(change, of, now_ms, false)
    }

    /// Has texts in `channel` go signed in for `hours` from now, or ends
    /// that with 0 ([`Community::signed_now`]).
    ///
    /// [`Community::signed_now`]: moose_core::community::Community::signed_now
    pub fn signed_sending(&mut self, channel: Id, hours: u64, now_ms: u64) -> bool {
        let now = now_ms / 1000;
        let server = self.session.server_clock().at(now);
        let head = self.community().map_or(0, |c| c.head_time);
        // By the server's clock, which it ends by, but never more than the
        // log takes after the entry's own time.
        let most = now.max(head).saturating_add(MAX_SIGNED_SECONDS);
        let until = match hours {
            0 => 0,
            hours => server.saturating_add(hours.saturating_mul(3600)).min(most),
        };
        let change = Change::EditChannel(pb::EditChannel {
            channel,
            signed_until: Some(until),
            ..Default::default()
        });
        self.queue_change(change, None, now_ms, false)
    }

    /// [`Engine::change`], or with `anew` [`Engine::change_anew`].
    pub(crate) fn queue_change(
        &mut self,
        change: Change,
        of: Option<[u8; 16]>,
        now_ms: u64,
        anew: bool,
    ) -> bool {
        self.set_time(now_ms);
        self.news();
        // Said of one change, it holds for no later one like it.
        self.keep_queued_anew();
        if anew {
            self.names.remember_anew(&change);
        }
        let Some(mut c) = self.replay.community.clone().filter(|_| self.member()) else {
            self.fail(None, "Join the community first.");
            return false;
        };
        if self.is_reading() {
            self.fail(None, READING);
            return false;
        }
        if self.waits_for_names_key(&c, &change) {
            self.fail(None, self.no_names_key());
            return false;
        }
        let entry = sign_entry(
            &self.keys.identity,
            c.head_sequence + 1,
            Some(c.head_hash),
            self.next_time(&c),
            change.clone(),
        );
        if let Err(e) = c
            .check_new(&entry)
            .and_then(|()| c.apply(&entry).map(|_| ()))
        {
            self.fail(None, change_refused(&e));
            return false;
        }
        let mut asked = self.made_now(change);
        asked.of = of.or(asked.of);
        self.changes_mut().push_back(asked);
        self.keep(Keep::Soon);
        self.submit_next();
        self.pump();
        true
    }

    /// How many changes the server hasn't answered for yet.
    pub fn changes_waiting(&self) -> usize {
        self.out.requests.changes_waiting()
    }

    /// When the next change to `c` is dated ([`Clock::next_time`]).
    pub(crate) fn next_time(&self, c: &Community) -> u64 {
        self.out.clock.next_time(c)
    }

    /// Submits an entry, carrying this device's key packages when the
    /// entry is what makes the device a reader.
    pub(crate) fn submit(&mut self, entry: Signed, claim_token: String) {
        let key_packages = match open_change(&entry) {
            Some(
                Change::Found(_)
                | Change::Join(_)
                | Change::UpdateIdentity(_)
                | Change::RotateIdentity(_),
            ) => {
                self.session.set_published(true);
                let offered = self.key_packages();
                self.out.requests.set_offered(offered);
                self.out.requests.offered().cloned()
            }
            _ => None,
        };
        self.out.requests.set_submitting(true);
        self.out.requests.clear_submitted();
        self.request(
            Pending::Submit(entry.clone()),
            Request::SubmitEntry(pb::SubmitEntry {
                entry: Some(entry),
                claim_token,
                relay: None,
                key_packages,
            }),
        );
    }

    pub(crate) fn submit_next(&mut self) {
        if self.out.requests.submitting()
            || self.fetching_entries()
            || self.giving_back()
            || self.log_differs()
            || self.layout.pending().is_some()
            || self.out.requests.has_unanswered()
            || (self.is_reading() && !self.changes().is_empty())
        {
            return;
        }
        self.look_at_changes();
        let Some(Asked { change, made, of }) = self.changes_mut().pop_front() else {
            self.out.requests.clear_changes_landed();
            return;
        };
        if matches!(change, Change::UpdateIdentity(_)) && !self.log_needs_document() {
            // Another of this identity's devices carried the document into
            // the log first: sent again, it would be refused as changing
            // nothing. Its key packages, which that entry would have
            // carried, go on their own. Its retry is over, so the next
            // change gets one of its own.
            self.set_retried(false);
            self.out.requests.set_races(0);
            self.publish_once_listed();
            return self.submit_next();
        }
        let Some(c) = &self.replay.community else {
            self.changes_mut().push_front(Asked { change, made, of });
            return;
        };
        let change = match change {
            // A move builds on the entry it is signed after.
            Change::HubMove(m) => Change::HubMove(pb::HubMove {
                base_sequence: c.head_sequence,
                ..m
            }),
            other => other,
        };
        let ends_tokens = only_renews(&change);
        if ends_tokens && !self.renewal_is_due() {
            self.outbox.renewing_over();
            return self.submit_next();
        }
        let binds = only_binds(&change);
        if binds && !self.may_bind() {
            // Bound since, or no longer for all to see that its member is there.
            self.plan_binding();
            return self.submit_next();
        }
        let renews = self.renews_names_key(&change);
        let change = if renews {
            // Another app has named a key, or the nickname is another.
            let anew = self.names.holds_no_key();
            let again = if anew {
                self.nickname_anew(c)
            } else {
                self.nickname_again(c)
            };
            let Some(change) = again else {
                let retried = self.out.requests.take_retried();
                if anew && retried {
                    self.fail(None, self.no_names_key());
                }
                return self.submit_next();
            };
            change
        } else {
            change
        };
        if self.waits_for_names_key(c, &change) {
            // What allowed it without a key is so no more: someone came
            // meanwhile, who may hold it.
            self.fail(None, self.no_names_key());
            return self.submit_next();
        }
        let community = c.kind == pb::SpaceKind::Community;
        let plain = change.clone();
        let mut change = change;
        let (key, step) = if renews && self.names.holds_no_key() {
            let (key, step) = self.names.next_step(&self.keys.identity, c);
            if let Change::SetNickname(n) = &mut change
                && n.sealed_nickname == [0]
            {
                let mine = c.members.get(&self.identity());
                let plain = mine.map_or("", |m| m.nickname.as_str());
                n.sealed_nickname =
                    core_names::seal(&key, core_names::Field::Nickname, plain.as_bytes());
            }
            (Some(key), Some(step))
        } else if ends_tokens || binds {
            // What it is for and nothing else.
            (None, None)
        } else {
            self.names_key_for(c, &change)
        };
        if let Some(key) = key {
            core_names::seal_change(&mut change, &key, community);
        }
        // Apps from before sealed names compare plain nicknames alone, and
        // refuse one equal to the member's current one as changing
        // nothing: a sealed nickname's placeholder differs from it.
        if let Change::SetNickname(n) = &mut change
            && !n.sealed_nickname.is_empty()
        {
            let current = PublicKey::from_bytes(&n.member)
                .ok()
                .and_then(|m| c.members.get(&m))
                .map(|m| m.nickname.as_str());
            if current == Some(n.nickname.as_str()) {
                n.nickname = core_names::other_placeholder(&n.nickname).to_owned();
            }
        }
        // What was lost to a failover, which more than one device may bring.
        let carrying = match &change {
            Change::LostBranch(_) => true,
            Change::Kick(_)
            | Change::Ban(_)
            | Change::Timeout(_)
            | Change::RevokeInvite(_)
            | Change::DeleteWebhook(_)
            | Change::RotateWebhook(_)
            | Change::DeleteChannel(_)
            | Change::ReplicaSet(_) => made.is_none(),
            Change::SetCommunity(s) => made.is_none() && taken_over::only_closes(s),
            _ => false,
        };
        let commitment = self.own_commitment();
        let sign = |change: Change, step: Option<pb::NamesKeyStep>| {
            let signed = |commitment| {
                let next = c.head_sequence + 1;
                let (head, at) = (Some(c.head_hash), self.next_time(c));
                let (change, step) = (change.clone(), step.clone());
                sign_entry_with(
                    &self.keys.identity,
                    next,
                    head,
                    at,
                    change,
                    step,
                    commitment,
                )
            };
            let entry = signed(commitment.clone());
            // One with no room for it leaves it to the next.
            if commitment.is_empty() || entry.body.len() <= moose_core::community::MAX_ENTRY_BYTES {
                entry
            } else {
                signed(Vec::new())
            }
        };
        let entry = if step.is_none() || core_names::writes_name(&plain, community) {
            sign(change, step)
        } else {
            // One that writes no name goes without where it has no room.
            Some(sign(change.clone(), step))
                .filter(|e| e.body.len() <= moose_core::community::MAX_ENTRY_BYTES)
                .unwrap_or_else(|| sign(change, None))
        };
        let closes = matches!(&plain, Change::SetCommunity(_));
        let closed = closes && c.join_policy != moose_core::community::JoinPolicy::Open;
        if carrying && (closed || c.clone().apply(&entry).is_err()) {
            // Another member's device carried it meanwhile.
            self.set_retried(false);
            self.out.requests.set_races(0);
            return self.submit_next();
        }
        if renews && !self.names.names_key_stands(c, &entry) {
            return self.submit_next();
        }
        self.submit(entry, String::new());
        *self.out.requests.submitted_mut() = Some(Asked {
            change: plain,
            made,
            of,
        });
    }

    /// `change`, which a person makes now ([`Asked::as_made`]).
    pub(crate) fn made_now(&self, change: Change) -> Asked {
        let Some(c) = &self.replay.community else {
            return change.into();
        };
        let renews = self.renews_names_key(&change);
        let mut asked = Asked::as_made(change, c, renews, self.out.clock.now, self.signed_in());
        let of = divergence::taken_over::deleted_by(&asked.change);
        asked.of = of.and_then(|(channel, id)| self.reference_at(channel, id, &self.here()));
        asked
    }

    /// Takes the person's deletions as a moderator that wait, made before
    /// entry `before` or all: they name messages by numbers of the hub then.
    pub(crate) fn take_waiting_deletions(
        &mut self,
        before: Option<u64>,
    ) -> Vec<(u64, u64, Option<[u8; 16]>)> {
        self.out
            .requests
            .take_waiting_deletions(&self.replay.log, before)
    }

    /// The server found something else in the place of the entry sent: the
    /// log says what.
    pub(crate) fn unanswered_refused(&mut self, entry: &Signed, asked: Asked) {
        self.out.requests.unanswered_refused(entry, asked);
        self.keep(Keep::Soon);
        self.fetch_entries();
    }

    /// The server won't have `entry`, which stood for `asked`, and says why:
    /// those queued behind it go on, but for what touched the same. `anew`:
    /// it may only have been too old by the server's clock, which is ahead of
    /// this one.
    pub(crate) fn change_refused_for_good(
        &mut self,
        entry: &Signed,
        asked: Option<Asked>,
        anew: bool,
        why: String,
    ) {
        let around = Around {
            now: self.out.clock.now,
            me: self.identity(),
            community: self.replay.community.as_ref(),
        };
        let left = self
            .out
            .requests
            .change_refused_for_good(&around, entry, asked, anew, why);
        match left {
            ForGood::SignsAnew => {}
            ForGood::Alone(why) => self.fail(None, why),
            ForGood::WithOthers(lost) => lost.tell(&mut self.out),
        }
        self.submit_next();
    }

    /// Settles what is unanswered, the log being whole.
    pub(crate) fn settle_unanswered(&mut self) {
        if !self.signed_in()
            || self.fetching_entries()
            || self.out.requests.submitting()
            || self.is_reading()
        {
            return;
        }
        let around = Around {
            now: self.out.clock.now,
            me: self.identity(),
            community: self.replay.community.as_ref(),
        };
        let settled = self
            .out
            .requests
            .settle_unanswered(&around, &self.replay.log);
        match settled {
            Some(Settled::Landed(entry, change)) => self.named_names_key(&entry, Some(&change)),
            Some(Settled::Lost(lost)) => lost.tell(&mut self.out),
            Some(Settled::Again(entry, asked)) => {
                self.submit(entry, String::new());
                *self.out.requests.submitted_mut() = Some(asked);
            }
            None => {}
        }
    }

    /// Holds the person's changes waiting against what came into the log
    /// since each was made, and drops those not to be made any more.
    pub(crate) fn look_at_changes(&mut self) {
        let lost = self.out.requests.look_at_changes(
            self.out.clock,
            &self.keys.identity,
            self.replay.community.as_ref(),
            &self.replay.log,
        );
        lost.tell(&mut self.out);
    }
}
