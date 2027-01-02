//! The passes that this device reads with: tokens that name nobody, each shown
//! with every request until it ends.
//!
//! In the community each is for a channel and reads all channels of its group,
//! as those have the same readers: one of READ for the files and the messages of
//! the last weeks, one of READ_OLDER for everything, where this device may read
//! that. They are asked for always for the same channel of a group
//! ([`Scope`]), all together, and with the other tokens of the hour whether or
//! not anything is read. So asking says nothing of what is. By themselves they
//! are asked for only where those ended, and then again all together.
//!
//! In a conversation all members are given the same one, for files alone
//! ([`tokens::shared_input`]), so a file asked for with it was asked for by
//! some member. Asked for as a file is opened, it would still tell whose
//! device is about to read one. So it is fetched as soon as the conversation is
//! open and each time it ends ([`Outbox::pass_tick`]).
//!
//! A server could give one member a pass unlike everybody else's, and know
//! their reading by it. So only one is shown that is of the server's hour, of
//! the log's newest entry that ended any and of the number everybody is told,
//! and that the server's published key made.

use std::collections::{BTreeMap, BTreeSet};

use moose_core::community::{Hash, Id};
use moose_core::tokens::{self, Blinded, Class};
use moose_proto::{Message as _, v1 as pb};

use super::wallet::WINDOW_MS;
use super::{Around, Outbox};
use crate::out::Out;
use crate::random_below;
use crate::requests::ANY_CHANNEL;

/// How long after passes were asked for they may be again (ms), and twice that
/// for each time the server took none of them since, up to some number.
const READ_EVERY_MS: u64 = 3000;
const DOUBLED_AT_MOST: u32 = 4;
/// How long after the server gave none another is asked for (ms).
const READ_REFUSED_MS: u64 = 60_000;
/// How far this device's clock may be from the server's for anything to be read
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

/// What messages of a channel are asked for with.
#[derive(Debug)]
pub(crate) enum Reads {
    With(Box<pb::TokenPayment>),
    /// Once there is one.
    Later,
    /// The log doesn't let this device read there.
    Never,
}

/// What the passes of one channel are asked for.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Scope {
    /// The first channel of its group.
    recent: Id,
    /// The first of those whose history the same people may read, where this
    /// person may.
    older: Option<Id>,
}

/// What a pass is asked for and what for.
type Key = (Id, Class);

/// Of a conversation, for its files.
const SHARED: Key = (0, Class::Read);

/// One engine's passes.
#[derive(Debug, Default)]
pub(crate) struct Passes {
    held: BTreeMap<Key, pb::TokenPayment>,
    /// When that of a conversation is fetched next, Unix ms, while it is due,
    /// and after which change of who its members are.
    at: Option<(u64, u64)>,
    /// What each channel that this device reads is read with, by the log up to
    /// the entry of this hash, and with the groups' names known or not.
    scopes: BTreeMap<Id, Scope>,
    scopes_of: Option<(Hash, bool)>,
    /// Those still to be asked for, where one request doesn't hold them all.
    left: Vec<(Id, Class, usize)>,
    /// When they were last asked for by themselves, Unix ms.
    asked_ms: Option<u64>,
    /// How often in a row the server took none, or gave none of now.
    refused: u32,
    /// When the server gave none of these, Unix ms.
    given_none: BTreeMap<Key, u64>,
    /// The pass each request under way showed, by the request's id.
    shown: BTreeMap<u64, Vec<u8>>,
    /// The person was told that their clock keeps them from reading.
    clock_told: bool,
    /// Messages are asked for on the connection and with no pass, for the
    /// tests that look at what is asked and not how.
    #[cfg(test)]
    pub(super) needed: bool,
}

impl Passes {
    /// What files of `channel` are read with; those of a channel that the log
    /// doesn't know, as one that is gone, with that of any.
    fn for_files(&self, channel: Id) -> Option<Key> {
        let of = self.scopes.get(&channel);
        let scope = of.or_else(|| self.scopes.values().min_by_key(|s| s.recent));
        scope.map(|s| (s.recent, Class::Read))
    }

    /// What messages of `channel` are read with, or the profiles of members, for
    /// [`ANY_CHANNEL`].
    fn for_messages(&self, channel: Id) -> Option<Key> {
        if channel == ANY_CHANNEL {
            return self.for_files(channel);
        }
        let scope = self.scopes.get(&channel)?;
        Some(match scope.older {
            Some(older) => (older, Class::ReadOlder),
            None => (scope.recent, Class::Read),
        })
    }

    /// All there are.
    fn keys(&self) -> BTreeSet<Key> {
        let scopes = self.scopes.values();
        let of = |s: &Scope| {
            let older = s.older.map(|older| (older, Class::ReadOlder));
            [Some((s.recent, Class::Read)), older]
        };
        scopes.flat_map(of).flatten().collect()
    }

    /// When they may be asked for again, Unix ms; 0 for now.
    fn next_ask(&self) -> u64 {
        let wait = READ_EVERY_MS << self.refused.min(DOUBLED_AT_MOST);
        self.asked_ms.map_or(0, |at| at + wait)
    }

    /// None of those held is shown any more.
    pub(super) fn forget(&mut self) {
        self.held.clear();
    }

    /// What is under way goes with the connection, and what the server refused
    /// on it says nothing of the next.
    pub(super) fn disconnected(&mut self) {
        self.shown.clear();
        self.left.clear();
        self.given_none.clear();
        self.refused = 0;
        self.asked_ms = None;
    }

    /// The server went back to an older state: everything here was of before.
    pub(super) fn moved(&mut self) {
        *self = Self {
            clock_told: self.clock_told,
            #[cfg(test)]
            needed: self.needed,
            ..Self::default()
        };
    }
}

impl Outbox {
    /// Whether messages of this space are read by a pass: a conversation's are
    /// asked for on the connection.
    pub(crate) fn reads_by_pass(&self, around: &Around<'_>) -> bool {
        #[cfg(test)]
        if !self.passes.needed {
            return false;
        }
        around.session.space() == 0
    }

    /// Works out what each channel is read with, where the log moved on.
    pub(super) fn look_at_scopes(&mut self, around: &Around<'_>) {
        let Some(c) = around.community() else {
            return;
        };
        let of = (c.head_hash, around.seen.layout.pending().is_some());
        if self.passes.scopes_of == Some(of) {
            return;
        }
        self.passes.scopes_of = Some(of);
        // What the server refused may have been for a change that came now.
        self.passes.refused = 0;
        self.passes.given_none.clear();
        self.passes.scopes.clear();
        if around.session.space() != 0 {
            return;
        }
        let readers = &around.seen.replay.tracker.readers;
        let device = &around.seen.device;
        let history = |channel| readers.get(&channel).map(|r| &r.history);
        let mut slots = BTreeMap::<Id, Vec<Id>>::new();
        for channel in around.seen.text_channel_ids() {
            let reads = readers.get(&channel);
            if reads.is_some_and(|r| r.devices.contains_key(device)) {
                let slot = around.seen.slot_of(channel).unwrap_or(channel);
                slots.entry(slot).or_default().push(channel);
            }
        }
        for channels in slots.values_mut() {
            channels.sort_unstable();
            let recent = channels[0];
            // The first channel of each set of people who read the history.
            let mut firsts: Vec<Id> = Vec::new();
            for &channel in channels.iter() {
                let first = firsts.iter().find(|f| history(**f) == history(channel));
                let first = first.copied().unwrap_or_else(|| {
                    firsts.push(channel);
                    channel
                });
                let may = history(channel).is_some_and(|h| h.contains(&around.seen.me));
                let older = may.then_some(first);
                self.passes.scopes.insert(channel, Scope { recent, older });
            }
        }
    }

    /// One token for each of this device's passes.
    pub(super) fn pass_batches(&self) -> Vec<(Id, Class, usize)> {
        let keys = self.passes.keys().into_iter();
        keys.map(|(channel, class)| (channel, class, 1)).collect()
    }

    /// What a file of `channel` is asked for with now.
    pub(crate) fn read_pass(
        &mut self,
        around: &Around<'_>,
        out: &mut Out,
        channel: Id,
    ) -> ReadPass {
        if around.session.signed_in() && !around.session.member() {
            return ReadPass::Left;
        }
        self.look_at_scopes(around);
        let key = if around.session.space() == 0 {
            self.passes.for_files(channel)
        } else {
            Some(SHARED)
        };
        let Some(key) = key else {
            return ReadPass::Coming;
        };
        match self.pass_of(around, out, key) {
            Ok(pass) => ReadPass::Ready(pass.encode_to_vec()),
            Err(why) => why,
        }
    }

    /// What messages of `channel`, in the community, are asked for with now, or
    /// the profiles of its members, for [`ANY_CHANNEL`].
    pub(crate) fn reads_with(&mut self, around: &Around<'_>, out: &mut Out, channel: Id) -> Reads {
        self.look_at_scopes(around);
        let Some(key) = self.passes.for_messages(channel) else {
            // The log may have yet to come, or to list this device.
            return match around.seen.lists_this_device() {
                true => Reads::Never,
                false => Reads::Later,
            };
        };
        match self.pass_of(around, out, key) {
            Ok(pass) => Reads::With(Box::new(pass)),
            Err(why) => {
                if why == ReadPass::ClockOff
                    && !std::mem::replace(&mut self.passes.clock_told, true)
                {
                    let why = "Your device's clock is more than 5 minutes off, so messages can't be fetched. Set it to update automatically.";
                    out.fail(None, why);
                }
                Reads::Later
            }
        }
    }

    /// The pass for `key`, or why there is none now.
    fn pass_of(
        &mut self,
        around: &Around<'_>,
        out: &mut Out,
        key: Key,
    ) -> Result<pb::TokenPayment, ReadPass> {
        if let Some(pass) = self.passes.held.get(&key) {
            if self.may_show(around, pass) {
                return Ok(pass.clone());
            }
            // For changes that this device has still to read.
            if around.community().is_none_or(|c| c.rights < pass.rights) {
                return Err(ReadPass::Coming);
            }
        }
        self.passes.held.remove(&key);
        if self.read_hour(around).is_none() {
            return Err(ReadPass::ClockOff);
        }
        let pass = self.read_token(around, out, key)?;
        self.passes.held.insert(key, pass.clone());
        Ok(pass)
    }

    /// Whether `pass` is good now, as far as this device knows.
    fn may_show(&self, around: &Around<'_>, pass: &pb::TokenPayment) -> bool {
        self.good_now(around, pass)
            || self.read_hour(around) == Some(pass.period) && self.not_ended(around, pass)
    }

    /// The server takes `pass` no longer: another is asked for next.
    pub(crate) fn read_pass_over(&mut self, pass: &[u8]) {
        self.passes
            .held
            .retain(|_, held| held.encode_to_vec() != pass);
    }

    /// The request `id` goes with `pass`.
    pub(crate) fn pass_shown(&mut self, id: u64, pass: &pb::TokenPayment) {
        self.passes.shown.insert(id, pass.encode_to_vec());
    }

    /// The request `id` was answered, and its pass `taken`. One that wasn't is
    /// shown no more.
    pub(crate) fn pass_answered(&mut self, id: u64, taken: bool) {
        let Some(pass) = self.passes.shown.remove(&id) else {
            return;
        };
        if taken {
            self.passes.refused = 0;
            return;
        }
        let held = self.passes.held.len();
        self.read_pass_over(&pass);
        // Several requests may have shown the same one.
        if self.passes.held.len() < held {
            self.passes.refused += 1;
        }
    }

    /// The request `id` wasn't answered at all.
    pub(crate) fn pass_unanswered(&mut self, id: u64) {
        self.passes.shown.remove(&id);
    }

    /// Whether messages of `channel` may be asked for now, without changing
    /// anything.
    pub(crate) fn may_read_now(&self, around: &Around<'_>, channel: Id) -> bool {
        let Some(c) = around.community() else {
            return false;
        };
        let known = self
            .passes
            .scopes_of
            .is_some_and(|(hash, _)| hash == c.head_hash);
        let key = self.passes.for_messages(channel);
        let held = key.and_then(|key| self.passes.held.get(&key));
        known && held.is_some_and(|pass| self.may_show(around, pass))
    }

    /// When to look again for messages that wait for a pass, Unix ms; `None`
    /// where something else has to come first.
    pub(crate) fn reads_wakeup(&self, around: &Around<'_>) -> Option<u64> {
        let asks = around.session.signed_in() && around.session.member() && !self.is_fetching();
        let now_ms = around.clock.now_ms;
        let refused = self.passes.given_none.values().max();
        let refused = refused.map_or(0, |at| at + READ_REFUSED_MS);
        // It wasn't asked for just now, when it could have been.
        let least = now_ms + READ_EVERY_MS;
        let at = match self.passes.next_ask() {
            at if at > now_ms => at,
            _ if refused > now_ms => refused,
            _ => least,
        };
        asks.then_some(at)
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
        self.passes.held.get(&SHARED).is_some_and(good)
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
            self.passes.at = None;
            return;
        }
        let (now_ms, rights) = (
            around.clock.now_ms,
            around.community().map_or(0, |c| c.rights),
        );
        let held = self.passes.held.get(&SHARED);
        // For changes that this device has still to read.
        if held.is_some_and(|p| p.rights > rights) {
            self.passes.at = None;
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
        let planned = self.passes.at.filter(|(_, after)| *after == rights);
        let (at, _) = *self
            .passes
            .at
            .insert(planned.unwrap_or((now_ms + wait, rights)));
        if now_ms >= at && !self.is_fetching() {
            self.passes.at = Some((now_ms + WINDOW_MS, rights));
            self.fetch_passes(around, out);
        }
    }

    /// When [`Outbox::pass_tick`] next has work, Unix ms.
    pub(super) fn pass_wakeup(&self, around: &Around<'_>) -> Option<u64> {
        if !self.may_share_pass(around) {
            return None;
        }
        let hour = self.read_hour(around)?;
        let rights = around.community().map_or(0, |c| c.rights);
        let held = self.passes.held.get(&SHARED);
        let ahead = held.is_some_and(|p| p.rights > rights);
        if !ahead && !self.holds_pass_of(around, hour) {
            let planned = self.passes.at.filter(|(_, after)| *after == rights);
            return Some(planned.map_or(around.clock.now_ms, |(at, _)| at));
        }
        let turned = around.server_now() % tokens::PERIOD_SECONDS;
        Some(around.clock.now_ms + (tokens::PERIOD_SECONDS - turned) * 1000)
    }

    /// Asks for this device's passes by themselves: all of them, whichever is
    /// wanted.
    fn fetch_passes(&mut self, around: &Around<'_>, out: &mut Out) {
        let batches = if around.session.space() == 0 {
            self.pass_batches()
        } else {
            vec![(SHARED.0, SHARED.1, 1)]
        };
        self.passes.left = self.fetch_tokens(around, out, batches);
    }

    /// A READ or READ_OLDER token from the wallet, for a pass. `Coming` while
    /// one is on its way, or it isn't known yet whether everybody else gets
    /// those of the same rights; `None` where the server gives this member none.
    fn read_token(
        &mut self,
        around: &Around<'_>,
        out: &mut Out,
        key: Key,
    ) -> Result<pb::TokenPayment, ReadPass> {
        if !self.wallet_current(around) {
            self.sealing.clear_wallet();
        }
        let ahead = around
            .community()
            .is_none_or(|c| c.rights < self.sealing.rights);
        if ahead {
            return Err(ReadPass::Coming);
        }
        if let Some(token) = self.pay(key.0, key.1, 1) {
            return Ok(token);
        }
        let now_ms = around.clock.now_ms;
        let refused = self.passes.given_none.get(&key);
        if refused.is_some_and(|at| now_ms < at + READ_REFUSED_MS) {
            return Err(ReadPass::None);
        }
        if !self.is_fetching()
            && around.session.signed_in()
            && around.session.member()
            && now_ms >= self.passes.next_ask()
        {
            self.passes.asked_ms = Some(now_ms);
            self.fetch_passes(around, out);
        }
        Err(ReadPass::Coming)
    }

    /// The hour that this device reads in: the server's, as there is no other
    /// way to read where a clock is a little off. By it a server could tell
    /// somebody's reading from everybody else's only as an hour turns, and it
    /// sees what is read with one pass as it is. `None` where the clock is so
    /// far off that the hours differ for longer.
    fn read_hour(&self, around: &Around<'_>) -> Option<u64> {
        let here = around.clock.now;
        let servers = around.session.server_clock().at(here);
        let hour = tokens::period(servers);
        (servers.abs_diff(here) <= READ_CLOCK_OFF_SECONDS || hour == tokens::period(here))
            .then_some(hour)
    }

    /// The passes asked for by themselves came: those are kept that everybody
    /// else gets too.
    pub(super) fn passes_came(
        &mut self,
        around: &Around<'_>,
        out: &mut Out,
        key: &[u8; 32],
        asked: Vec<(Id, Class, Blinded)>,
        answer: pb::SendTokens,
    ) {
        let (rights, ended, period) = (answer.rights, answer.ended, answer.period);
        if self.read_hour(around) != Some(period)
            || around.community().is_none_or(|c| rights < c.rights)
            || ended != self.sealing.numbers.number()
        {
            self.passes.left.clear();
            self.passes.refused += 1;
            return;
        }
        let space = around.session.space();
        let mut issued = answer.batches.into_iter();
        for (channel, class, blinded) in asked {
            let issued = issued.next().unwrap_or_default();
            let info = tokens::info(space, class, channel, (rights, ended), period);
            let got = blinded.finish(key, &info, &issued.evaluated, &issued.proof);
            let token = got.ok().and_then(|got| got.into_iter().next());
            // None, or one that could mark who shows it.
            let Some(token) = token else {
                let given_none = &mut self.passes.given_none;
                given_none.insert((channel, class), around.clock.now_ms);
                continue;
            };
            self.passes.given_none.remove(&(channel, class));
            let pass = pb::TokenPayment {
                rights,
                ended,
                period,
                tokens: vec![pb::SendToken {
                    input: token.input.to_vec(),
                    output: token.output,
                }],
                channel,
                older: class == Class::ReadOlder,
            };
            self.passes.held.insert((channel, class), pass);
        }
        let left = std::mem::take(&mut self.passes.left);
        self.passes.left = self.fetch_tokens(around, out, left);
    }

    /// The server gave no answer to the passes asked for, or refused to.
    pub(super) fn passes_refused(&mut self, now_ms: u64, asked: &[(Id, Class, Blinded)]) {
        self.passes.left.clear();
        for (channel, class, _) in asked.iter().filter(|a| a.1.is_pass()) {
            self.passes.given_none.insert((*channel, *class), now_ms);
        }
    }
}

#[cfg(test)]
mod tests {
    use moose_core::tokens::TokenKey;
    use moose_proto::v1::{client_frame::Request, community_entry::Change};

    use super::*;
    use crate::Event;
    use crate::names::names_keys::Read;
    use crate::{Pending, Reply};
    use moose_core::keys::PublicKey;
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
                ..Default::default()
            }],
            places: Vec::new(),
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
        r.e.read_pass(0, now_ms)
    }

    /// Lets time pass until `at`, or until the pass is asked for.
    fn until(r: &mut Read, at: u64) -> bool {
        // What is waited for is chosen from now on.
        r.e.tick(r.e.now_ms());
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

    // -- Messages -----------------------------------------------------------

    /// A member who reads `channels` more, half an hour into an hour.
    fn reads(channels: usize) -> Read {
        let mut r = Read::joined();
        let by = r.owner_key();
        for n in 0..channels {
            r.write(
                &by,
                crate::names::names_keys::channel(&format!("{n}")),
                None,
            );
        }
        r.e.outbox_mut().passes.needed = true;
        let hour = tokens::period(r.e.now()) + 1;
        r.e.set_time(hour * HOUR_MS + HOUR_MS / 2);
        r.e.clear_queued_requests();
        r.e.take();
        r.e.take_sealed();
        r
    }

    fn ask(r: &mut Read, channel: Id, before: u64) {
        let history = pb::GetHistory {
            channel,
            before,
            limit: 50,
            ..Default::default()
        };
        let pending = Pending::History {
            channel,
            back: None,
        };
        r.e.request(pending, Request::GetHistory(history));
        r.e.pump();
    }

    /// The passes asked for since, each as what it is asked for; the server
    /// gives those that `gives` says.
    fn given(r: &mut Read, key: &TokenKey, gives: bool) -> Vec<Key> {
        r.requests();
        let (rights, period) = (r.log().rights, tokens::period(r.e.now()));
        let asked = r.e.inflight_requests().values().find_map(|(_, request)| {
            let Request::GetSendTokens(asked) = request else {
                return None;
            };
            Some(asked.batches.clone())
        });
        let Some(asked) = asked else {
            return vec![];
        };
        let class = |b: &pb::TokenBatch| Class::from_u32(b.class).unwrap();
        let issued = asked.iter().map(|b| {
            if !gives {
                return pb::IssuedTokens::default();
            }
            let info = tokens::info(0, class(b), b.channel, (rights, 0), period);
            let issued = key.issue(&info, &b.blinded).unwrap();
            pb::IssuedTokens {
                evaluated: issued.evaluated,
                proof: issued.proof,
                ..Default::default()
            }
        });
        let tokens = pb::SendTokens {
            key: key.public().to_vec(),
            rights,
            ended: 0,
            period,
            batches: issued.collect(),
            places: Vec::new(),
        };
        r.answer(|p| matches!(p, Pending::Tokens), Reply::SendTokens(tokens));
        asked.iter().map(|b| (b.channel, class(b))).collect()
    }

    /// The pages posted since, by the engine's ids.
    fn posted(r: &mut Read) -> Vec<(u64, pb::GetHistory)> {
        r.e.pump();
        let frames = r.e.take_sealed().into_iter().map(|(id, frame)| {
            let frame = pb::ClientFrame::decode(frame.as_slice()).unwrap();
            assert_eq!((frame.request_id, frame.space), (0, 0));
            let Some(Request::GetHistory(h)) = frame.request else {
                panic!("posted {:?}", frame.request);
            };
            (id, h)
        });
        frames.collect()
    }

    fn answered(r: &mut Read, id: u64, reply: Reply) {
        let frame = pb::ServerFrame {
            space: 0,
            frame: Some(pb::server_frame::Frame::Response(pb::Response {
                request_id: 0,
                result: Some(reply),
            })),
        };
        let now_ms = r.e.now_ms();
        r.e.receive_sealed(id, &frame.encode_to_vec(), now_ms)
            .unwrap();
    }

    fn refusal(code: pb::ErrorCode) -> Reply {
        Reply::Error(pb::Error {
            code: code.into(),
            ..Default::default()
        })
    }

    #[test]
    fn asking_for_a_pass_says_nothing_of_what_is_read() {
        let key = TokenKey::generate();
        let all = |wanted: usize| {
            let mut r = reads(2);
            let channels = r.e.outbox_around().seen.text_channel_ids();
            assert_eq!(channels.len(), 3);
            ask(&mut r, channels[wanted], 0);
            assert!(posted(&mut r).is_empty(), "not before there is one");
            let asked = given(&mut r, &key, true);
            let [(_, page)] = &posted(&mut r)[..] else {
                panic!("one page was asked for");
            };
            let pass = page.pass.as_ref().unwrap();
            assert_eq!(page.channel, channels[wanted]);
            assert!(pass.older && pass.channel == channels[wanted]);
            // The next page goes by the same one, and asks for none.
            ask(&mut r, channels[wanted], 90);
            assert_eq!(posted(&mut r)[0].1.pass.as_ref(), Some(pass));
            assert!(given(&mut r, &key, true).is_empty());
            (channels, asked)
        };
        let (channels, asked) = all(0);
        let both = |&c: &Id| [(c, Class::Read), (c, Class::ReadOlder)];
        assert_eq!(asked, channels.iter().flat_map(both).collect::<Vec<_>>());
        assert_eq!(all(2).1, asked);
    }

    /// Who goes back along links isn't named either: they go by the pass for
    /// older messages, and wait for it.
    #[test]
    fn links_are_asked_for_by_the_pass_for_older_messages() {
        let key = TokenKey::generate();
        let mut r = reads(0);
        let channel = r.channel;
        let walk = pb::GetKeyLinks {
            channel,
            through: 9,
            ..Default::default()
        };
        let pending = Pending::LinksWalked {
            channel,
            through: 9,
            above: 0,
        };
        r.e.request(pending, Request::GetKeyLinks(walk.clone()));
        r.e.pump();
        assert!(r.e.take_sealed().is_empty());
        given(&mut r, &key, true);
        r.e.pump();
        let [(id, frame)] = &r.e.take_sealed()[..] else {
            panic!("they were asked for once");
        };
        let frame = pb::ClientFrame::decode(frame.as_slice()).unwrap();
        let Some(Request::GetKeyLinks(asked)) = frame.request else {
            panic!("posted {:?}", frame.request);
        };
        let pass = asked.pass.unwrap();
        assert!(pass.older && pass.channel == channel);
        answered(&mut r, *id, Reply::KeyLinks(pb::KeyLinks::default()));
        r.e.pump();
        assert!(r.e.take_sealed().is_empty());

        // Who looks whether they are good is signed in, as with what they put
        // then, which would show whose pass it was.
        r.e.take();
        let look = pb::GetKeyLinks { look: true, ..walk };
        let pending = Pending::LinksLookedAt {
            channel,
            through: 9,
        };
        r.e.request(pending, Request::GetKeyLinks(look.clone()));
        r.e.pump();
        assert!(r.e.take_sealed().is_empty());
        let frames = r.e.take().0.into_iter();
        let asked = frames.map(|f| pb::ClientFrame::decode(f.as_slice()).unwrap().request);
        let links = |r: &Option<Request>| matches!(r, Some(Request::GetKeyLinks(_)));
        let asked: Vec<_> = asked.filter(links).collect();
        assert_eq!(asked, [Some(Request::GetKeyLinks(look))]);
    }

    /// What is posted now but pages, with the engine's ids.
    fn sent(r: &mut Read) -> Vec<(u64, Request)> {
        r.e.pump();
        let frames = r.e.take_sealed().into_iter().map(|(id, frame)| {
            let frame = pb::ClientFrame::decode(frame.as_slice()).unwrap();
            (id, frame.request.unwrap())
        });
        frames.collect()
    }

    #[test]
    fn profiles_are_asked_for_by_the_pass_of_whichever_channel() {
        let key = TokenKey::generate();
        let mut r = reads(1);
        let (who, now_ms) = (Person::new().id(), r.e.now_ms());
        r.e.load_profiles(vec![who], now_ms);
        assert!(sent(&mut r).is_empty(), "not before there is a pass");
        given(&mut r, &key, true);
        let asked = sent(&mut r);
        let [(id, Request::GetProfiles(p))] = &asked[..] else {
            panic!("{asked:?}");
        };
        let pass = p.pass.as_ref().unwrap();
        assert_eq!((pass.channel, pass.older), (r.channel, false));
        // A void pass has it asked again, by itself.
        answered(&mut r, *id, refusal(pb::ErrorCode::StaleToken));
        given(&mut r, &key, true);
        let at = r.e.next_wakeup().unwrap();
        r.e.tick(at);
        given(&mut r, &key, true);
        let (id, _) = sent(&mut r).pop().expect("asked again");
        let profile = |of: PublicKey| pb::AccountProfile {
            account: of.to_vec(),
            sealed: vec![1],
        };
        r.e.events_mut().clear();
        let profiles = vec![profile(who), profile(Person::new().id())];
        answered(&mut r, id, Reply::Profiles(pb::Profiles { profiles }));
        let came = Some(vec![(who, vec![1])]);
        let told = Event::Profiles {
            asked: vec![who],
            came,
        };
        assert_eq!(*r.e.events_mut(), [told]);
    }

    /// A report says nothing on the connection, and goes once what every app
    /// fetches has come. Lost on the way, it goes again the same.
    #[test]
    fn a_report_goes_with_a_token_that_was_not_asked_for_it() {
        let key = TokenKey::generate();
        let mut r = reads(0);
        // Started for the second time in this hour: not at once.
        r.e.outbox_mut().sealing.fetched_in = tokens::period(r.e.now());
        r.e.set_sealed_sending(true);
        let channel = r.channel;
        let filing = crate::messages::filing::Filing::on(channel);
        r.e.filings().push(filing, b"?".to_vec());
        r.e.sealing_tick();
        let asks_keys =
            |(_, request): &(u64, Request)| matches!(request, Request::GetReportKeys(_));
        assert!(sent(&mut r).is_empty());
        assert!(!r.requests().iter().any(asks_keys));
        let at = r.e.now_ms() + WINDOW_MS;
        r.e.tick(at);
        let asked = given(&mut r, &key, true);
        assert!(
            asked.contains(&(0, Class::Report)) && asked.len() > 3,
            "{asked:?}"
        );
        let owner = r.owner_key();
        let keys = vec![moose_core::report::report_key(&owner.device)];
        let keys = Reply::ReportKeys(pb::ReportKeys { keys });
        r.answer(|p| matches!(p, Pending::ReportKeys), keys);
        let first = sent(&mut r);
        let [(id, Request::SubmitReport(report))] = &first[..] else {
            panic!("{first:?}");
        };
        assert!(report.payment.is_some() && report.pass.is_some());
        r.e.sealed_unposted(*id, at);
        let wakes = r.e.next_wakeup().unwrap();
        r.e.tick(wakes);
        let again = sent(&mut r);
        assert_eq!(again[0].1, first[0].1);
        answered(&mut r, again[0].0, Reply::Ok(Default::default()));
        let (_, events) = r.e.take();
        let reported = |e: &Event| matches!(e, Event::Reported { reached: 1, .. });
        assert!(events.iter().any(reported), "{events:?}");

        // The next has no token left, and asks for none alone.
        let filing = crate::messages::filing::Filing::on(channel);
        r.e.filings().push(filing, b"?".to_vec());
        assert!(sent(&mut r).is_empty());
        assert!(given(&mut r, &key, true).is_empty());
        let at = r.e.now_ms() + WINDOW_MS;
        r.e.tick(at);
        assert_eq!(given(&mut r, &key, true), asked);
        assert_eq!(sent(&mut r).len(), 1);
    }

    /// What is posted leaves no gap in the numbers that the server sees.
    #[test]
    fn the_connection_doesnt_tell_that_something_was_posted() {
        let key = TokenKey::generate();
        let mut r = reads(0);
        let channel = r.channel;
        ask(&mut r, channel, 0);
        given(&mut r, &key, true);
        let head = |r: &mut Read| {
            let ask = Request::GetHead(pb::GetHead::default());
            r.e.request(Pending::Head, ask);
            r.e.pump();
            r.requests().last().unwrap().0
        };
        let first = head(&mut r);
        assert!(!posted(&mut r).is_empty());
        for before in 1..5 {
            ask(&mut r, channel, before);
        }
        assert_eq!(posted(&mut r).len(), 4);
        assert_eq!(head(&mut r), first + 1);
    }

    #[test]
    fn page_asked_again_after_void_pass() {
        let key = TokenKey::generate();
        let mut r = reads(1);
        let channel = r.channel;
        ask(&mut r, channel, 70);
        ask(&mut r, channel, 60);
        given(&mut r, &key, true);
        let pages = posted(&mut r);
        assert_eq!(pages.len(), 2);
        for (id, _) in &pages {
            answered(&mut r, *id, refusal(pb::ErrorCode::StaleToken));
        }
        // Another is asked for after a while, and not by the page's channel.
        assert!(posted(&mut r).is_empty());
        assert!(given(&mut r, &key, true).is_empty());
        let at = r.e.next_wakeup().expect("it looks again");
        assert!(at > r.e.now_ms() && at <= r.e.now_ms() + 2 * READ_EVERY_MS);
        r.e.tick(at);
        assert_eq!(given(&mut r, &key, true).len(), 4);
        let again = posted(&mut r);
        let before = |pages: &[(u64, pb::GetHistory)]| {
            let of = pages.iter().map(|(_, h)| h.before);
            of.collect::<BTreeSet<_>>()
        };
        assert_eq!(before(&again), before(&pages));
        assert!(again.iter().all(|(_, h)| h.pass != pages[0].1.pass));

        // An answer that never came says nothing of the pass.
        r.e.sealed_unposted(again[0].0, at);
        let wakes = r.e.next_wakeup().unwrap();
        r.e.tick(wakes);
        assert_eq!(posted(&mut r)[0].1.pass, again[0].1.pass);
    }

    /// The log says so, and the server isn't asked.
    #[test]
    fn a_page_of_a_channel_that_closed_is_given_up() {
        let key = TokenKey::generate();
        let mut r = reads(0);
        let (by, channel) = (r.owner_key(), r.channel);
        ask(&mut r, channel, 0);
        let hidden = pb::SetOverwrite {
            target: Some(pb::set_overwrite::Target::Channel(channel)),
            subject: Some(pb::set_overwrite::Subject::Role(0)),
            allow: 0,
            deny: moose_core::permissions::Permissions::VIEW_CHANNEL.0,
        };
        r.write(&by, Change::SetOverwrite(hidden), None);
        r.e.pump();
        given(&mut r, &key, true);
        assert!(posted(&mut r).is_empty());
        let now_ms = r.e.now_ms();
        assert!(r.e.out.requests.channels_read(now_ms).is_empty());
    }

    /// Where the server gives none, pages wait and it isn't asked without end.
    #[test]
    fn a_server_that_gives_no_pass_is_asked_now_and_then() {
        let key = TokenKey::generate();
        let mut r = reads(0);
        let (channel, from) = (r.channel, r.e.now_ms());
        ask(&mut r, channel, 0);
        let mut asked = 0;
        while r.e.now_ms() < from + 10 * 60_000 {
            asked += usize::from(!given(&mut r, &key, false).is_empty());
            assert!(posted(&mut r).is_empty());
            let wakes = r.e.next_wakeup().unwrap();
            assert!(wakes > r.e.now_ms(), "it is woken without end");
            r.e.tick(wakes);
        }
        assert!((5..=11).contains(&asked), "{asked}");
        given(&mut r, &key, true);
        let at = r.e.now_ms() + READ_REFUSED_MS;
        r.e.tick(at);
        given(&mut r, &key, true);
        assert_eq!(posted(&mut r).len(), 1);
    }

    #[test]
    fn a_clock_that_keeps_messages_away_is_told_of_once() {
        let mut r = reads(0);
        let (channel, now) = (r.channel, r.e.now());
        r.e.hear_server_clock(now + 7200, now);
        ask(&mut r, channel, 0);
        ask(&mut r, channel, 9);
        let (_, events) = r.e.take();
        let told = |e: &&crate::Event| {
            matches!(e, crate::Event::Failed { message, .. }
                if message.starts_with("Your device's clock is"))
        };
        assert_eq!(events.iter().filter(told).count(), 1);
        assert!(posted(&mut r).is_empty());
    }
}
