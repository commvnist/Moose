//! The person's changes: signed and submitted, and until the server has
//! answered for them, what the requests are given to decide by and what they
//! leave to be done.

use crate::approval::{Approval, FOR_A_CHANGE_MS};
use crate::requests::unanswered::{Around, ForGood, Settled};
use crate::*;

impl Engine {
    /// Signs `change` as this member and submits it once the changes
    /// queued before it land. A change the log's rules refuse at the
    /// current head gets [`Event::Failed`] at once, saying why; one the server
    /// refuses later gets it then.
    /// Returns whether the change was queued.
    pub fn change(&mut self, change: Change, now_ms: u64) -> bool {
        self.queue_change(change, None, now_ms, false)
    }

    /// As [`Engine::change`], approved by `way`, the key of the person's
    /// password or recovery key ([`Engine::takes_approval`]). It is held for a
    /// minute at most, to sign again where others came first. `anew`: as with
    /// [`Engine::change_anew`].
    pub fn change_approved(
        &mut self,
        change: Change,
        way: SigningKey,
        now_ms: u64,
        anew: bool,
    ) -> bool {
        self.queue_change(change, Some(way), now_ms, anew)
    }

    /// Whether `change` by this member gives power, and so takes their password
    /// or recovery key as well.
    pub fn takes_approval(&self, change: &Change) -> bool {
        let Some(c) = &self.replay.community else {
            return false;
        };
        c.needs_second(&self.identity(), change, self.next_time(c))
    }

    /// As [`Engine::change`], of a moderator's deletion of message `id`.
    pub fn delete_as_moderator(&mut self, channel: Id, id: u64, now_ms: u64) -> bool {
        let change = Change::DeleteMessage(pb::DeleteMessage {
            channel,
            message_id: id.to_be_bytes().to_vec(),
        });
        self.queue_change(change, None, now_ms, false)
    }

    /// [`Engine::change`], or with `anew` [`Engine::change_anew`].
    pub(crate) fn queue_change(
        &mut self,
        change: Change,
        way: Option<SigningKey>,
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
        if self.waits_for_names_key(&c, &change) {
            self.fail(None, self.no_names_key());
            return false;
        }
        let at = self.next_time(&c);
        self.keys.list_in(&mut c, at);
        let entry = sign_approved(
            self.keys.signer(),
            way.as_ref().map(|way| (way, &c.root_hash)),
            c.head_sequence + 1,
            Some(c.head_hash),
            self.next_time(&c),
            change.clone(),
            None,
        );
        if let Err(e) = c
            .check_new(&entry)
            .and_then(|()| c.apply(&entry).map(|_| ()))
        {
            self.fail(None, change_refused(&e));
            return false;
        }
        let mut asked = self.made_now(change);
        let until = self.out.clock.now_ms + FOR_A_CHANGE_MS;
        asked.approval = way.map(|way| Approval::new(way, until));
        self.changes_mut().push_back(asked);
        if self.log_needs_steps() {
            self.queue_steps();
        }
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

    /// Key packages for the entry that makes this device a reader.
    fn packages_go_along(&mut self) -> Option<pb::PublishKeyPackages> {
        self.session.set_published(true);
        let offered = self.key_packages();
        self.out.requests.set_offered(offered);
        self.out.requests.offered().cloned()
    }

    /// Submits an entry, carrying this device's key packages when the
    /// entry is what makes the device a reader.
    pub(crate) fn submit(&mut self, entry: Signed, claim_token: String) {
        let key_packages = match open_change(&entry) {
            Some(Change::Found(_) | Change::Join(_)) => self.packages_go_along(),
            // Where the log lists the device, the server has its packages.
            Some(Change::Account(_)) if !self.log_lists_this_device() => self.packages_go_along(),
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
        {
            return;
        }
        self.look_at_changes();
        let Some(asked) = self.changes_mut().pop_front() else {
            self.out.requests.clear_changes_landed();
            return;
        };
        let Asked {
            change,
            made,
            approval,
        } = asked;
        let brings_steps = matches!(change, Change::Account(_));
        // What the log lacks by now, which may be less or more.
        let change = match &self.replay.community {
            Some(c) if brings_steps => self.keys.steps_for(c),
            _ => Some(change),
        };
        let Some(change) = change else {
            // Another device of this account, or anybody else, brought them
            // first: sent again, they would be refused as changing nothing.
            // The key packages, which that entry would have carried, go on
            // their own. Its retry is over, so the next change gets one of its
            // own.
            self.set_retried(false);
            self.out.requests.set_races(0);
            self.publish_once_listed();
            return self.submit_next();
        };
        let Some(c) = &self.replay.community else {
            self.changes_mut().push_front(Asked {
                change,
                made,
                approval,
            });
            return;
        };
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
            let (key, step) = self.names.next_step(self.keys.secrets.newest(), c);
            if let Change::SetNickname(n) = &mut change
                && n.sealed_nickname == [0]
            {
                let mine = c.members.get(&self.identity());
                let plain = mine.map_or("", |m| m.nickname.as_str());
                n.sealed_nickname =
                    core_names::seal(&key, core_names::Field::Nickname, plain.as_bytes());
            }
            (Some(key), Some(step))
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
        let sign = |change: Change, step: Option<pb::NamesKeyStep>| {
            let (next, head) = (c.head_sequence + 1, Some(c.head_hash));
            let way = { approval.as_ref() }.and_then(|a| a.way(self.out.clock.now_ms));
            sign_approved(
                self.keys.signer(),
                way.map(|way| (way, &c.root_hash)),
                next,
                head,
                self.next_time(c),
                change,
                step,
            )
        };
        let entry = if step.is_none() || core_names::writes_name(&plain, community) {
            sign(change, step)
        } else {
            // One that writes no name goes without where it has no room.
            Some(sign(change.clone(), step))
                .filter(|e| e.body.len() <= moose_core::community::MAX_ENTRY_BYTES)
                .unwrap_or_else(|| sign(change, None))
        };
        if renews && !self.names.names_key_stands(c, &entry) {
            return self.submit_next();
        }
        self.submit(entry, String::new());
        *self.out.requests.submitted_mut() = Some(Asked {
            change: plain,
            made,
            approval,
        });
    }

    /// `change`, which a person makes now ([`Asked::as_made`]).
    pub(crate) fn made_now(&self, change: Change) -> Asked {
        let Some(c) = &self.replay.community else {
            return change.into();
        };
        let renews = self.renews_names_key(&change);
        Asked::as_made(change, c, renews, self.out.clock.now, self.signed_in())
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
        if !self.signed_in() || self.fetching_entries() || self.out.requests.submitting() {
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
            &self.keys,
            self.replay.community.as_ref(),
            &self.replay.log,
        );
        lost.tell(&mut self.out);
    }

    /// Lets go of what approves changes once its time is over. Those that still
    /// wait for the server then aren't made.
    pub(crate) fn approvals_tick(&mut self) {
        if self.out.requests.end_approvals(self.out.clock.now_ms) {
            self.look_at_changes();
        }
    }
}
