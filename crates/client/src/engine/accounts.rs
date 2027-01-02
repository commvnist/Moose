//! Accounts' chains in the engine: this account's, which the server and every
//! log of it follow, and those of others as they come.

use crate::accounts::{self, common};
use crate::*;

impl Engine {
    /// This account's chain, as far as this device knows it.
    pub fn account(&self) -> &Arc<AccountState> {
        &self.keys.account
    }

    /// The newest chain of `who` known here: a member, one who left, or this
    /// account.
    pub fn account_of(&self, who: &PublicKey) -> Option<&Arc<AccountState>> {
        if *who == self.identity() {
            return Some(&self.keys.account);
        }
        self.accounts.newest(self.replay.community.as_ref(), who)
    }

    /// Takes steps of this account that the app got elsewhere: those it made
    /// itself once the server has them, or those it read there. They go into
    /// the log before whatever else this device signs, unless somebody put
    /// them there. Steps dated ahead of `now_ms`, or that part from what is
    /// held, change nothing.
    pub fn take_account(&mut self, account: &pb::Account, now_ms: u64) -> Took {
        self.set_time(now_ms);
        let took = self.take_own(&account.steps, false);
        self.pump();
        took
    }

    /// Takes `steps` of this account. `tell`: the app hasn't them yet.
    pub(crate) fn take_own(&mut self, steps: &[Signed], tell: bool) -> Took {
        let took = accounts::take(&self.keys.account, steps, self.out.clock.now);
        match &took {
            Took::Newer(next) => {
                self.own_account_goes_to(next.clone(), tell);
                if self.signed_in() && self.member() {
                    self.caught_up();
                }
            }
            Took::Parted => self.tell_parted(self.identity()),
            _ => {}
        }
        took
    }

    fn own_account_goes_to(&mut self, next: Arc<AccountState>, tell: bool) {
        self.keys.account = next.clone();
        self.accounts.goes_to(next.clone());
        self.keep(Keep::State);
        let account = next.to_proto(0);
        if next.device(&self.device_key()).is_none() {
            return self.out.tell(Event::TakenOff { account });
        }
        if tell {
            self.out.tell(Event::OwnAccount { account });
        }
    }

    fn tell_parted(&mut self, who: PublicKey) {
        if self.accounts.parted(who) {
            self.out.tell(Event::AccountParted { who });
        }
    }

    /// The server tells of somebody's newest steps.
    pub(crate) fn account_steps_came(&mut self, account: &pb::Account) {
        let Ok(who) = PublicKey::from_bytes(&account.account) else {
            return;
        };
        if who == self.identity() {
            if let Took::Wrong = self.take_own(&account.steps, true) {
                // They go on from steps this device has yet to hear of.
                self.ask_own_steps(self.keys.account.steps().len());
            }
            return;
        }
        let Some(held) = self.account_of(&who) else {
            return;
        };
        match accounts::take(held, &account.steps, self.out.clock.now) {
            Took::Newer(next) => {
                self.accounts.goes_to(next);
                self.sync_calls();
                self.update_trust();
                self.out.tell(Event::AccountMoved { who });
            }
            Took::Parted => self.tell_parted(who),
            _ => {}
        }
    }

    /// After an entry of the log took steps of the account `who`.
    pub(crate) fn logged_account_moved(&mut self, who: &[u8]) {
        let (Some(c), Ok(who)) = (&self.replay.community, PublicKey::from_bytes(who)) else {
            return;
        };
        let logged = c.account(&who).cloned();
        if self.accounts.log_moved(c, &who) {
            self.tell_parted(who);
        }
        if who == self.identity()
            && let Some(logged) = logged
            && accounts::goes_on(&self.keys.account, &logged)
        {
            self.own_account_goes_to(logged, true);
        }
    }

    // -- This account and the server -------------------------------------------

    /// Signed in: where the server holds less of this account it is given the
    /// rest, and where it holds something else, that is asked for.
    pub(crate) fn compare_account(&mut self, number: u32, head: &[u8]) {
        let Ok(head) = <[u8; 32]>::try_from(head) else {
            return;
        };
        let own = &self.keys.account;
        if *own.head() == head {
            return;
        }
        if own.reaches(number, &head) {
            return self.give_own_steps(number as usize + 1);
        }
        let held = own.steps().len();
        self.ask_own_steps(if number as usize >= held { held } else { 0 });
    }

    fn ask_own_steps(&mut self, skip: usize) {
        let account = self.identity().to_vec();
        self.request(
            Pending::OwnSteps { skip },
            Request::GetSteps(pb::GetSteps {
                account,
                skip: skip as u32,
            }),
        );
    }

    fn give_own_steps(&mut self, skip: usize) {
        let account = Some(self.keys.account.to_proto(skip));
        self.request(
            Pending::GiveSteps { skip },
            Request::GiveSteps(pb::GiveSteps { account }),
        );
    }

    /// The server's answer to [`Pending::OwnSteps`].
    pub(crate) fn own_steps_came(&mut self, skip: usize, account: &pb::Account) {
        match self.take_own(&account.steps, true) {
            // The server's goes another way from further back.
            Took::Wrong if skip > 0 => self.ask_own_steps(0),
            Took::Older => self.give_own_steps(0),
            _ => {}
        }
    }

    /// The server took steps of this account, and answers with what it holds
    /// beyond them.
    pub(crate) fn own_steps_given(&mut self, account: &pb::Account) {
        self.take_own(&account.steps, true);
    }

    /// It didn't take those after the first `skip`.
    pub(crate) fn own_steps_refused(&mut self, skip: usize, code: ErrorCode) {
        if code == ErrorCode::StaleHead && skip > 0 {
            self.give_own_steps(0);
        }
    }

    /// The server doesn't know this device, and shows the chain it goes by.
    /// Returns whether that settles it: the device was taken off, or the
    /// server lacks steps, which go along the next time.
    pub(crate) fn sign_in_by_steps(&mut self, account: &pb::Account) -> bool {
        let took = self.take_own(&account.steps, true);
        let device = self.device_key();
        let own = &self.keys.account;
        match took {
            Took::Newer(next) => next.device(&device).is_none(),
            Took::Known | Took::Older if own.device(&device).is_some() => {
                let there = AccountState::replay(&account.steps);
                let skip = there.map_or(0, |there| common(own, &there));
                let first = self.session.hands_in_after(skip);
                if first {
                    self.out.tell(Event::ConnectAgain);
                }
                first
            }
            _ => false,
        }
    }

    // -- This account and the log ------------------------------------------------

    /// The log lacks steps of this account that it would take.
    pub(super) fn log_needs_steps(&self) -> bool {
        let c = self.replay.community.as_ref();
        c.is_some_and(|c| self.keys.steps_for(c).is_some())
    }

    /// Queues what the log lacks of this account ahead of every other change.
    pub(super) fn queue_steps(&mut self) {
        let c = self.replay.community.as_ref();
        if let Some(change) = c.and_then(|c| self.keys.steps_for(c)) {
            self.out.requests.queue_own_steps(change);
        }
    }
}
