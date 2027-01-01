//! The person's changes until the server has answered for them: what the
//! requests are given to decide by, and what they leave to be done.

use crate::requests::unanswered::{Around, ForGood, Settled};
use crate::*;

impl Engine {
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
