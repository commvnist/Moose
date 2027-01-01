//! Ending the tokens that a suspended account, or a removed device, may hold
//! (`RenewRights`). Tokens name nobody, so all of a community's end together,
//! by an entry that changes nothing else: an empty `SetCommunity`. The server
//! knows of a suspension and the log doesn't, so the server asks for it, and
//! one app of a member who manages the community writes it by itself.
//!
//! What the server can gain by asking for no reason is that everybody fetches
//! tokens again, which it could have them do anyway by taking none. So an app
//! writes one only where the log holds fewer than [`HOURLY`] of the last
//! hour, whoever wrote them and from whichever device. There is no least time
//! between two, which a second suspension would have to wait out.

use moose_core::permissions::Permissions;
use moose_proto::v1::{self as pb, community_entry::Change};

use crate::decode_entry;

use super::{Around, Outbox};
use crate::only_renews;
use crate::out::Out;
use crate::random_below;

/// Each app asked waits between these, so that mostly one writes.
const LEAST_MS: u64 = 1_000;
const SPREAD_MS: u64 = 9_000;
/// What the lists of changes say of such an entry, after its author's name.
pub const RENEWED: &str = "ended what a suspended account or a removed device could still send";
/// The most such entries an hour in a log. The server asks for no more than
/// two of them for devices that members removed.
const HOURLY: usize = 6;

/// What a tick of renewal leaves to do.
#[must_use]
pub(crate) enum Renewal {
    Nothing,
    /// The entry waits with the other changes: it is to be submitted.
    Submit,
}

/// An entry this app is to write.
#[derive(Debug, Clone, Copy)]
pub(crate) struct Renewing {
    at: u64,
    /// The log's newest entry that ended tokens, when it was asked: another
    /// since does the same.
    rights: u64,
}

impl Outbox {
    /// The server asks for one.
    pub(crate) fn asked_to_renew_rights(
        &mut self,
        around: &Around<'_>,
        log_differs: bool,
        offline: Option<bool>,
    ) {
        let community = around.community();
        let Some(c) = community.filter(|_| self.may_renew_rights(around, log_differs, offline))
        else {
            return;
        };
        if self.renewing.is_some_and(|r| r.rights == c.rights) || self.renewed_enough(around) {
            return;
        }
        self.renewing = Some(Renewing {
            at: around.clock.now_ms + LEAST_MS + random_below(SPREAD_MS),
            rights: c.rights,
        });
    }

    /// Not where the member appears offline, for the entry would show they
    /// aren't. A locked device runs no engine.
    fn may_renew_rights(
        &self,
        around: &Around<'_>,
        log_differs: bool,
        offline: Option<bool>,
    ) -> bool {
        let me = around.seen.me;
        around.session.signed_in()
            && around.session.member()
            && !around.session.is_reading()
            && !log_differs
            && offline == Some(false)
            && around.community().is_some_and(|c| {
                c.kind == pb::SpaceKind::Community
                    && c.base_permissions(&me).contains(Permissions::MANAGE_SERVER)
            })
    }

    /// Whether the log holds as many of the last hour as it may. The log is
    /// what a person's devices share, and what a new connection doesn't
    /// change.
    fn renewed_enough(&self, around: &Around<'_>) -> bool {
        let since = around.clock.now.saturating_sub(60 * 60);
        // Entries are in order of time.
        let lately = around.seen.replay.log.iter().rev().map_while(|signed| {
            let entry = decode_entry(signed)?;
            (entry.created_at > since).then_some(entry)
        });
        let renew = lately.filter_map(|e| e.change).filter(only_renews);
        renew.take(HOURLY).count() == HOURLY
    }

    /// Whether one this app is about to write is still needed: nothing has
    /// ended tokens since it was asked.
    pub(crate) fn renewal_is_due(
        &self,
        around: &Around<'_>,
        log_differs: bool,
        offline: Option<bool>,
    ) -> bool {
        let rights = around.community().map(|c| c.rights);
        self.may_renew_rights(around, log_differs, offline)
            && self.renewing.is_some_and(|r| Some(r.rights) == rights)
            && !self.renewed_enough(around)
    }

    pub(crate) fn renewing_wakeup(&self, around: &Around<'_>, out: &Out) -> Option<u64> {
        let r = self.renewing.filter(|r| r.at != u64::MAX)?;
        // What is under way may end them as well.
        let waits = out.requests.submitting() || !out.requests.changes().is_empty();
        (!waits && around.session.signed_in()).then_some(r.at)
    }

    /// Sets up the entry once its time has come.
    pub(crate) fn renewing_tick(
        &mut self,
        around: &Around<'_>,
        out: &mut Out,
        log_differs: bool,
        offline: Option<bool>,
    ) -> Renewal {
        let wakeup = self.renewing_wakeup(around, out);
        if !wakeup.is_some_and(|at| around.clock.now_ms >= at) {
            return Renewal::Nothing;
        }
        if !self.renewal_is_due(around, log_differs, offline) {
            self.renewing = None;
            return Renewal::Nothing;
        }
        if let Some(r) = &mut self.renewing {
            r.at = u64::MAX;
        }
        out.requests
            .changes_mut()
            .push_back(Change::SetCommunity(pb::SetCommunity::default()).into());
        Renewal::Submit
    }

    /// One not sent, or whose answer was lost, isn't kept for the next
    /// connection: the server asks again there if none landed.
    pub(crate) fn renewing_disconnected(&mut self, out: &mut Out) {
        self.renewing = None;
        out.requests
            .changes_mut()
            .retain(|asked| !only_renews(&asked.change));
    }

    /// The entry was taken, or refused: the server asks again if it must.
    pub(crate) fn renewing_over(&mut self) {
        self.renewing = None;
    }
}

#[cfg(test)]
mod tests {
    use moose_core::keys::SigningKey;
    use moose_proto::v1::ErrorCode;
    use moose_proto::v1::event::Event as E;

    use super::*;
    use crate::names::names_keys::Read;
    use crate::{Pending, Reply, Request, open_change};

    /// The server asks, and the wait passes: the changes then submitted.
    fn asked(r: &mut Read) -> Vec<Change> {
        r.e.event(Some(E::RenewRights(pb::RenewRights {})));
        after(r, LEAST_MS + SPREAD_MS)
    }

    fn after(r: &mut Read, ms: u64) -> Vec<Change> {
        let now = r.e.now_ms() + ms;
        r.e.tick(now);
        let requests = r.requests().into_iter();
        let entries = requests.filter_map(|(_, request)| match request {
            Request::SubmitEntry(s) => s.entry,
            _ => None,
        });
        entries.filter_map(|e| open_change(&e)).collect()
    }

    fn accept(r: &mut Read) {
        r.answer(
            |p| matches!(p, Pending::Submit(_)),
            Reply::EntryAccepted(pb::EntryAccepted::default()),
        );
    }

    fn empty() -> Vec<Change> {
        vec![Change::SetCommunity(pb::SetCommunity::default())]
    }

    #[test]
    fn asked_for_it_an_app_ends_tokens_with_an_entry_that_says_nothing_else() {
        let mut r = Read::owned();
        // Somebody left, so a new names key is due: not with this one.
        let gone = SigningKey::generate();
        r.admit(&gone);
        r.write(&gone, Change::Leave(pb::Leave {}), None);
        let rights = r.log().rights;
        r.e.event(Some(E::RenewRights(pb::RenewRights {})));
        assert_eq!(after(&mut r, LEAST_MS - 1), []);
        assert_eq!(after(&mut r, SPREAD_MS), empty());
        let key = r.log().names_key_newest;
        accept(&mut r);
        assert!(r.log().rights > rights);
        assert_eq!(r.log().names_key_newest, key);
    }

    #[test]
    fn six_in_an_hour_may_follow_at_once_and_then_none_whatever_the_server_asks() {
        let mut r = Read::owned();
        for hour in 0..2 {
            for n in 0..HOURLY {
                assert_eq!(asked(&mut r), empty(), "{hour} {n}");
                accept(&mut r);
            }
            // On another connection too.
            for _ in 0..9 {
                assert_eq!(asked(&mut r), []);
                r.e.disconnected();
                r.e.set_signed_in(true);
                assert_eq!(after(&mut r, 50_000), []);
            }
            assert_eq!(after(&mut r, 3_600_000), []);
        }
    }

    #[test]
    fn what_ended_tokens_meanwhile_by_whomever_leaves_nothing_to_write() {
        let mut r = Read::owned();
        let other = SigningKey::generate();
        r.admit(&other);
        r.e.event(Some(E::RenewRights(pb::RenewRights {})));
        r.write(&other, Change::Leave(pb::Leave {}), None);
        assert_eq!(after(&mut r, LEAST_MS + SPREAD_MS), []);
        assert_eq!(r.e.renewing_wakeup(), None);
    }

    #[test]
    fn only_an_app_that_may_write_by_itself_does() {
        let mut r = Read::joined();
        assert_eq!(asked(&mut r), [], "one who manages nothing");
        type Alter = fn(&mut Read);
        let refuse: [(&str, Alter); 3] = [
            ("appears offline", |r| r.e.seem_offline()),
            ("another log than the server's", |r| r.e.found_to_differ()),
            ("not signed in", |r| r.e.set_signed_in(false)),
        ];
        for (what, change) in refuse {
            let mut r = Read::owned();
            change(&mut r);
            assert_eq!(asked(&mut r), [], "{what}");
            let mut r = Read::owned();
            r.e.event(Some(E::RenewRights(pb::RenewRights {})));
            change(&mut r);
            assert_eq!(after(&mut r, LEAST_MS + SPREAD_MS), [], "{what}, since");
        }
    }

    #[test]
    fn a_refusal_of_it_is_told_to_nobody_and_it_is_tried_when_asked_again() {
        let mut r = Read::owned();
        assert_eq!(asked(&mut r), empty());
        r.e.events_mut().clear();
        r.answer(
            |p| matches!(p, Pending::Submit(_)),
            Reply::Error(pb::Error {
                code: ErrorCode::NotPermitted.into(),
                ..Default::default()
            }),
        );
        assert!(r.e.events().is_empty(), "{:?}", r.e.events());
        assert_eq!(after(&mut r, 60_000), []);
        assert_eq!(asked(&mut r), empty());
    }

    #[test]
    fn one_whose_answer_was_lost_is_written_again_only_if_asked() {
        let mut r = Read::owned();
        assert_eq!(asked(&mut r), empty());
        r.e.disconnected();
        r.e.set_signed_in(true);
        assert_eq!(after(&mut r, 60_000), []);
        assert_eq!(asked(&mut r), empty());
    }
}
