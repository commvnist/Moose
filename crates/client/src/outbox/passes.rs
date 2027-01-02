//! The pass that this device reads files of a space with: a token that names
//! nobody, shown with each file until it ends. The community's is fetched with
//! the other tokens of the hour whether or not any file is read, and by itself
//! only where that one is used up or ended.
//!
//! In a conversation all members are given the same one
//! ([`tokens::shared_input`]), so a file asked for with it was asked for by
//! some member. Asked for as a file is opened, it would still tell whose
//! device is about to read one. So it is fetched as soon as the conversation is
//! open and each time it ends ([`Outbox::pass_tick`]).

use moose_core::community::Id;
use moose_core::tokens::{self, Blinded, Class};
use moose_proto::{Message as _, v1 as pb};

use super::wallet::WINDOW_MS;
use super::{Around, Outbox};
use crate::out::Out;
use crate::random_below;

/// How long after a READ token was asked for another may be (ms).
const READ_EVERY_MS: u64 = 3000;
/// How long after the server gave none another is asked for (ms).
const READ_REFUSED_MS: u64 = 60_000;
/// How far this device's clock may be from the server's for files to be read
/// also while the two are in different hours, seconds: as far as the server
/// takes what is signed.
const READ_CLOCK_OFF_SECONDS: u64 = 300;
/// What a file is asked for with.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ReadPass {
    /// This, an encoded `TokenPayment`, in the header `moose-pass`.
    Ready(Vec<u8>),
    /// One is on its way: ask again in a moment.
    Coming,
    /// The server gives this member no more for now.
    None,
    /// This person is no member any more.
    Left,
    /// This device's clock is too far off for one to be good.
    ClockOff,
}

impl Outbox {
    pub(crate) fn read_pass(&mut self, around: &Around<'_>, out: &mut Out) -> ReadPass {
        if around.session.signed_in() && !around.session.member() {
            return ReadPass::Left;
        }
        let hour = self.read_hour(around);
        if let Some(pass) = &self.pass {
            let of_hour = hour == Some(pass.period);
            if self.good_now(around, pass) || of_hour && self.not_ended(around, pass) {
                return ReadPass::Ready(pass.encode_to_vec());
            }
            // For changes that this device has still to read.
            if around.community().is_none_or(|c| c.rights < pass.rights) {
                return ReadPass::Coming;
            }
        }
        self.pass = None;
        if hour.is_none() {
            return ReadPass::ClockOff;
        }
        match self.read_token(around, out) {
            Ok(pass) => {
                let shown = pass.encode_to_vec();
                self.pass = Some(pass);
                ReadPass::Ready(shown)
            }
            Err(true) => ReadPass::Coming,
            Err(false) => ReadPass::None,
        }
    }

    /// The server takes `pass` no longer: another is asked for next.
    pub(crate) fn read_pass_over(&mut self, pass: &[u8]) {
        let over = |held: &pb::TokenPayment| held.encode_to_vec() == pass;
        if self.pass.as_ref().is_some_and(over) {
            self.pass = None;
        }
    }

    /// Whether this device may ask for the pass of its conversation now. One
    /// that the log doesn't list yet would be refused.
    fn may_share_pass(&self, around: &Around<'_>) -> bool {
        around.seen.lists_this_device() && around.session.signed_in() && around.session.member()
    }

    /// Whether the pass held is the newest there is, as far as this device
    /// knows, for `hour`.
    fn holds_pass_of(&self, around: &Around<'_>, hour: u64) -> bool {
        let good = |p: &pb::TokenPayment| p.period == hour && self.not_ended(around, p);
        self.pass.as_ref().is_some_and(good)
    }

    /// Fetches the pass of a conversation where it is due; called as time
    /// passes and as answers arrive.
    pub(super) fn pass_tick(&mut self, around: &Around<'_>, out: &mut Out) {
        if !self.may_share_pass(around) {
            return;
        }
        let Some(hour) = self.read_hour(around) else {
            return;
        };
        if self.holds_pass_of(around, hour) {
            self.pass_at = None;
            return;
        }
        let (now_ms, rights) = (
            around.clock.now_ms,
            around.community().map_or(0, |c| c.rights),
        );
        let held = self.pass.as_ref();
        // For changes that this device has still to read.
        if held.is_some_and(|p| p.rights > rights) {
            self.pass_at = None;
            return;
        }
        let turned_ms = around.server_now() % tokens::PERIOD_SECONDS * 1000;
        let wait = match held {
            // The server ended everybody's, in every conversation.
            Some(p) if p.rights == rights && p.period == hour => random_below(WINDOW_MS),
            // The hour turned for everybody, who still show the one before.
            Some(p) if p.rights == rights && turned_ms < WINDOW_MS => {
                random_below(WINDOW_MS - turned_ms)
            }
            // Just opened, or somebody here left or was removed.
            _ => 0,
        };
        // A moment chosen before somebody left is no longer waited for.
        let planned = self.pass_at.filter(|(_, after)| *after == rights);
        let (at, _) = *self
            .pass_at
            .insert(planned.unwrap_or((now_ms + wait, rights)));
        if now_ms >= at && !self.is_fetching() {
            self.pass_at = Some((now_ms + WINDOW_MS, rights));
            self.fetch_pass(around, out);
        }
    }

    /// When [`Outbox::pass_tick`] next has work, Unix ms.
    pub(super) fn pass_wakeup(&self, around: &Around<'_>) -> Option<u64> {
        if !self.may_share_pass(around) {
            return None;
        }
        let hour = self.read_hour(around)?;
        let rights = around.community().map_or(0, |c| c.rights);
        let ahead = self.pass.as_ref().is_some_and(|p| p.rights > rights);
        if !ahead && !self.holds_pass_of(around, hour) {
            let planned = self.pass_at.filter(|(_, after)| *after == rights);
            return Some(planned.map_or(around.clock.now_ms, |(at, _)| at));
        }
        let turned = around.server_now() % tokens::PERIOD_SECONDS;
        Some(around.clock.now_ms + (tokens::PERIOD_SECONDS - turned) * 1000)
    }

    /// Asks for a READ token by itself.
    pub(super) fn fetch_pass(&mut self, around: &Around<'_>, out: &mut Out) {
        self.fetch_tokens(around, out, vec![(0, Class::Read, 1)]);
    }

    /// A READ token. `Err(true)` while one is on its way, or it isn't known
    /// yet whether everybody else gets those of the same rights; `Err(false)`
    /// where the server gives this member none.
    pub(crate) fn read_token(
        &mut self,
        around: &Around<'_>,
        out: &mut Out,
    ) -> Result<pb::TokenPayment, bool> {
        const READ: (Id, Class) = (0, Class::Read);
        if !self.wallet_current(around) {
            self.sealing.clear_wallet();
        }
        let ahead = around
            .community()
            .is_none_or(|c| c.rights < self.sealing.rights);
        if ahead {
            return Err(true);
        }
        if let Some(token) = self.pay(READ.0, READ.1, 1) {
            return Ok(token);
        }
        let refused = self.sealing.read_refused_ms;
        if refused.is_some_and(|at| around.clock.now_ms < at + READ_REFUSED_MS) {
            return Err(false);
        }
        if !self.is_fetching()
            && around.session.signed_in()
            && around.session.member()
            && around.clock.now_ms >= self.sealing.read_asked_ms + READ_EVERY_MS
        {
            self.sealing.read_asked_ms = around.clock.now_ms;
            self.fetch_pass(around, out);
        }
        Err(true)
    }

    /// The hour that files are read in: the server's, as they are read in no
    /// other way where a clock is a little off. By it a server could tell
    /// somebody's reading from everybody else's only as an hour turns, and it
    /// sees what is read with one pass as it is. `None` where the clock is so
    /// far off that the hours differ for longer.
    pub(crate) fn read_hour(&self, around: &Around<'_>) -> Option<u64> {
        let here = around.clock.now;
        let servers = around.session.server_clock().at(here);
        let hour = tokens::period(servers);
        (servers.abs_diff(here) <= READ_CLOCK_OFF_SECONDS || hour == tokens::period(here))
            .then_some(hour)
    }

    /// The pass asked for by itself came, where it is one that everybody else
    /// gets too.
    pub(super) fn pass_came(
        &mut self,
        around: &Around<'_>,
        key: &[u8; 32],
        blinded: Blinded,
        answer: pb::SendTokens,
    ) {
        let (rights, ended, period) = (answer.rights, answer.ended, answer.period);
        if self.read_hour(around) != Some(period)
            || around.community().is_none_or(|c| rights < c.rights)
            || ended != self.sealing.numbers.number()
        {
            return;
        }
        let Some(issued) = answer.batches.into_iter().next() else {
            return;
        };
        let info = tokens::info(
            around.session.space(),
            Class::Read,
            0,
            (rights, ended),
            period,
        );
        let got = blinded.finish(key, &info, &issued.evaluated, &issued.proof);
        let token = got.ok().and_then(|got| got.into_iter().next());
        // None, or one that could mark who shows it.
        let Some(token) = token else {
            self.sealing.read_refused_ms = Some(around.clock.now_ms);
            return;
        };
        self.pass = Some(pb::TokenPayment {
            rights,
            ended,
            period,
            tokens: vec![pb::SendToken {
                input: token.input.to_vec(),
                output: token.output,
            }],
        });
    }
}

#[cfg(test)]
mod tests {
    use moose_core::tokens::TokenKey;
    use moose_proto::v1::{client_frame::Request, community_entry::Change};

    use super::*;
    use crate::names::names_keys::Read;
    use crate::{Pending, Reply};
    use moose_core::testing::Person;

    const HOUR_MS: u64 = tokens::PERIOD_SECONDS * 1000;
    const SPACE: u64 = 7;

    /// Somebody who has a conversation open, half an hour into an hour.
    fn opened() -> Read {
        let mut r = Read::joined();
        r.e.set_space(SPACE);
        let hour = tokens::period(r.e.now()) + 1;
        r.e.set_time(hour * HOUR_MS + HOUR_MS / 2);
        r
    }

    /// How often tokens were asked for since.
    fn asked(r: &mut Read) -> usize {
        let asks = |(_, request): &(u64, Request)| matches!(request, Request::GetSendTokens(_));
        r.requests().iter().filter(|r| asks(r)).count()
    }

    /// The server answers what was asked with the pass of now.
    fn answer(r: &mut Read, key: &TokenKey, ended: u64) {
        let (rights, period) = (r.log().rights, tokens::period(r.e.now()));
        let blinded = r.e.inflight_requests().values().find_map(|(_, request)| {
            let Request::GetSendTokens(asked) = request else {
                return None;
            };
            assert_eq!(asked.batches.len(), 1);
            assert_eq!(asked.batches[0].class, Class::Read.to_u32());
            Some(asked.batches[0].blinded.clone())
        });
        let info = tokens::info(SPACE, Class::Read, 0, (rights, ended), period);
        let issued = key.issue(&info, &blinded.expect("it asked")).unwrap();
        let tokens = pb::SendTokens {
            key: key.public().to_vec(),
            rights,
            ended,
            period,
            batches: vec![pb::IssuedTokens {
                evaluated: issued.evaluated,
                proof: issued.proof,
            }],
        };
        r.answer(|p| matches!(p, Pending::Tokens), Reply::SendTokens(tokens));
    }

    fn removes(r: &mut Read, whom: &Person) {
        let kick = pb::Kick {
            member: whom.id().to_vec(),
            ..Default::default()
        };
        let by = r.owner_key();
        r.write(&by, Change::Kick(kick), None);
    }

    fn pass(r: &mut Read) -> ReadPass {
        let now_ms = r.e.now_ms();
        r.e.read_pass(now_ms)
    }

    /// Lets time pass until `at`, or until the pass is asked for.
    fn until(r: &mut Read, at: u64) -> bool {
        while r.e.now_ms() < at {
            r.e.tick(at.min(r.e.now_ms() + 20_000));
            if asked(r) > 0 {
                return true;
            }
        }
        false
    }

    #[test]
    fn a_conversations_pass_is_fetched_before_any_file_is_opened() {
        let key = TokenKey::generate();
        let mut r = opened();
        let now_ms = r.e.now_ms();
        r.e.tick(now_ms);
        assert_eq!(asked(&mut r), 1, "as it opens");
        answer(&mut r, &key, 0);
        let first = pass(&mut r);
        assert!(matches!(first, ReadPass::Ready(_)), "{first:?}");
        assert_eq!(pass(&mut r), first);
        assert_eq!(asked(&mut r), 0, "none is asked for to open one");

        // Another member's app gets the same one.
        let mut other = opened();
        other.e.tick(now_ms);
        assert_eq!(asked(&mut other), 1);
        answer(&mut other, &key, 0);
        assert_eq!(pass(&mut other), first);
    }

    #[test]
    fn the_next_hours_pass_is_fetched_in_its_first_minutes() {
        let key = TokenKey::generate();
        let mut r = opened();
        let now_ms = r.e.now_ms();
        r.e.tick(now_ms);
        asked(&mut r);
        answer(&mut r, &key, 0);
        let first = pass(&mut r);
        let turns = now_ms + HOUR_MS / 2;
        assert_eq!(r.e.sealing_wakeup(), Some(turns));
        assert!(!until(&mut r, turns - 1000));
        assert!(until(&mut r, turns + WINDOW_MS + 1000));
        assert!(r.e.now_ms() >= turns);
        answer(&mut r, &key, 0);
        let second = pass(&mut r);
        assert!(matches!(second, ReadPass::Ready(_)), "{second:?}");
        assert_ne!(second, first);
    }

    #[test]
    fn a_pass_that_ended_is_fetched_anew() {
        let key = TokenKey::generate();
        let mut r = opened();
        let [one, two] = [Person::new(), Person::new()];
        r.admit(&one);
        r.admit(&two);
        let now_ms = r.e.now_ms();
        r.e.tick(now_ms);
        asked(&mut r);
        answer(&mut r, &key, 0);
        let first = pass(&mut r);

        // As somebody is removed: at once.
        removes(&mut r, &one);
        r.e.tick(now_ms);
        assert_eq!(asked(&mut r), 1);
        answer(&mut r, &key, 0);
        let second = pass(&mut r);
        assert_ne!(second, first);

        // The server ended everybody's: over some minutes.
        r.e.tokens_ended(4);
        assert!(until(&mut r, now_ms + WINDOW_MS));
        answer(&mut r, &key, 4);
        let third = pass(&mut r);
        assert!(matches!(third, ReadPass::Ready(_)), "{third:?}");

        // One that the server takes no longer isn't shown again.
        let ReadPass::Ready(shown) = third else {
            return;
        };
        r.e.read_pass_over(&shown);
        assert_eq!(pass(&mut r), ReadPass::Coming);
        let now_ms = r.e.now_ms();
        r.e.tick(now_ms);
        assert_eq!(asked(&mut r), 1);
        answer(&mut r, &key, 4);

        // Somebody removed in those minutes ends the wait.
        r.e.tokens_ended(5);
        r.e.tick(now_ms);
        let waited = asked(&mut r);
        removes(&mut r, &two);
        if waited == 0 {
            assert_eq!(r.e.sealing_wakeup(), Some(now_ms));
            r.e.tick(now_ms);
            assert_eq!(asked(&mut r), 1);
        }
    }

    #[test]
    fn somebody_who_was_removed_hears_why_a_file_doesnt_open() {
        let mut r = opened();
        r.e.set_member(false);
        assert_eq!(pass(&mut r), ReadPass::Left);
        let now_ms = r.e.now_ms();
        r.e.tick(now_ms);
        assert_eq!(asked(&mut r), 0);
    }
}
