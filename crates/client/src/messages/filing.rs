//! Reports on their way from this device to the moderators.
//!
//! A report goes with no session, paid for with a token that names nobody, and
//! with the pass that the reported message was read by. What it takes is never
//! asked for because somebody reports: the moderators' report keys and the
//! token come with the tokens every app fetches each hour. Where the token is
//! used up, all that is fetched in an hour is fetched once more, at a random
//! moment. So a report may wait here for some minutes, for as long as the app
//! is open. One whose answer was lost goes again as it was, and the server
//! stores it once.

use std::collections::{BTreeMap, VecDeque};

use moose_core::community::{Community, Id};
use moose_core::encryption::verify_sealed;
use moose_core::keys::PublicKey;
use moose_core::permissions::Permissions;
use moose_core::report::{self, MAX_COPIES};
use moose_proto::v1::{self as pb, ErrorCode};

use super::Around;
use crate::Whose;

/// How often a report is refused for its token or pass before it is given up:
/// the log may have moved on since it was made, and again meanwhile.
const STALE_AT_MOST: u8 = 4;
/// How often for anything that a newer log could mend.
const REFUSED_AT_MOST: u8 = 2;

/// A report being filed: the message, and what the reporter said.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Filing {
    pub(crate) channel: Id,
    pub(super) message: u64,
    pub(super) reason: pb::ReportReason,
    pub(super) comment: String,
}

#[cfg(test)]
impl Filing {
    /// A report of some message of `channel`.
    pub(crate) fn on(channel: Id) -> Self {
        Self {
            channel,
            message: 1,
            reason: pb::ReportReason::Other,
            comment: String::new(),
        }
    }
}

/// A report sealed to `reached` of the channel's `moderators`.
#[derive(Clone, Debug)]
pub(crate) struct ToFile {
    pub(crate) request: pb::SubmitReport,
    reached: usize,
    moderators: usize,
}

/// A report that waits, or is with the server.
#[derive(Debug)]
struct Filed {
    filing: Filing,
    /// The reported message as its author signed it.
    sealed: Vec<u8>,
    /// As it was sent, to be sent the same again.
    made: Option<ToFile>,
    with_server: bool,
    stale: u8,
    refused: u8,
    /// The person was told that it waits.
    told: bool,
}

/// What is to be done for the oldest report.
#[derive(Debug, PartialEq)]
pub(crate) enum Next {
    /// None waits, or it is with the server.
    Nothing,
    /// It goes again as it was.
    Again(Box<pb::SubmitReport>),
    /// It is to be made, and paid for, in this channel.
    Make(Id),
}

/// What became of the oldest report.
#[derive(Debug, PartialEq, Eq)]
pub(crate) enum Refused {
    /// It is made anew: the log or the tokens moved on.
    MadeAnew,
    /// Nothing more is done for it, in this channel.
    GivenUp(Id),
}

/// The reports of one engine, one at the server at a time, and the moderators'
/// report keys.
#[derive(Debug, Default)]
pub(crate) struct Filings {
    /// As the server gave them last; `None` before it did.
    keys: Option<Vec<pb::Signed>>,
    waiting: VecDeque<Filed>,
}

impl Filings {
    pub(crate) fn keys_came(&mut self, keys: Vec<pb::Signed>) {
        self.keys = Some(keys);
    }

    pub(crate) fn push(&mut self, filing: Filing, sealed: Vec<u8>) {
        self.waiting.push_back(Filed {
            filing,
            sealed,
            made: None,
            with_server: false,
            stale: 0,
            refused: 0,
            told: false,
        });
    }

    /// The channel of the oldest report, where it waits to be made.
    pub(crate) fn waits_in(&self) -> Option<Id> {
        let front = self.waiting.front().filter(|f| !f.with_server);
        front.map(|f| f.filing.channel)
    }

    pub(crate) fn next(&self) -> Next {
        match self.waiting.front() {
            Some(front) if !front.with_server => match &front.made {
                Some(made) => Next::Again(Box::new(made.request.clone())),
                None => Next::Make(front.filing.channel),
            },
            _ => Next::Nothing,
        }
    }

    /// The oldest report, sealed to the moderators; `None` while their keys
    /// haven't come.
    pub(crate) fn make(&self, around: &Around<'_>) -> Option<Result<ToFile, &'static str>> {
        let (front, keys) = (self.waiting.front()?, self.keys.as_ref()?);
        Some(around.to_moderators(&front.filing, &front.sealed, keys))
    }

    /// The oldest report goes to the server, as `made`, or as it was before.
    pub(crate) fn sent(&mut self, made: Option<ToFile>) {
        if let Some(front) = self.waiting.front_mut() {
            front.with_server = true;
            if made.is_some() {
                front.made = made;
            }
        }
    }

    /// Whether the person is to be told that the oldest report waits: once.
    pub(crate) fn tell_waits(&mut self) -> Option<Id> {
        let front = self.waiting.front_mut()?;
        (!std::mem::replace(&mut front.told, true)).then_some(front.filing.channel)
    }

    /// The server took the oldest report: its channel and message, and how
    /// many of how many moderators it reached.
    pub(crate) fn taken(&mut self) -> Option<(Id, u64, usize, usize)> {
        let front = self.waiting.pop_front()?;
        let (reached, moderators) = front.made.map_or((0, 0), |m| (m.reached, m.moderators));
        let filing = front.filing;
        Some((filing.channel, filing.message, reached, moderators))
    }

    /// The server refused the oldest report with `code`.
    pub(crate) fn refused(&mut self, code: ErrorCode) -> Option<Refused> {
        let front = self.waiting.front_mut()?;
        let again = match code {
            ErrorCode::StaleToken => {
                front.stale += 1;
                front.stale < STALE_AT_MOST
            }
            // A token that was spent, or a moderator whom the server's log
            // doesn't have any more.
            ErrorCode::NotPermitted => {
                front.refused += 1;
                front.refused < REFUSED_AT_MOST
            }
            _ => false,
        };
        if again {
            front.made = None;
            front.with_server = false;
            return Some(Refused::MadeAnew);
        }
        self.give_up().map(Refused::GivenUp)
    }

    /// Forgets the oldest report, and says in which channel it was.
    pub(crate) fn give_up(&mut self) -> Option<Id> {
        self.waiting.pop_front().map(|f| f.filing.channel)
    }

    /// The connection is gone: whether the one under way was stored isn't
    /// known, so it goes again as it is.
    pub(crate) fn disconnected(&mut self) {
        for filed in &mut self.waiting {
            filed.with_server = false;
        }
    }
}

/// The member who wrote the sealed message `sealed`, by the device that signed
/// it.
fn author_of(c: &Community, sealed: &[u8]) -> Option<PublicKey> {
    let written = verify_sealed(sealed).ok()?;
    let signer = c.signer(&written.identity, &written.device)?;
    c.is_member(&signer).then_some(signer)
}

impl Around<'_> {
    /// A report sealed to those this device's own replay shows are moderators'
    /// devices in its channel, of whose report keys `keys` are, one device per
    /// moderator first (their newest), then more up to 50. Who wrote the
    /// message isn't one of them. Or why nobody gets it.
    fn to_moderators(
        &self,
        filing: &Filing,
        sealed: &[u8],
        keys: &[pb::Signed],
    ) -> Result<ToFile, &'static str> {
        const NOBODY: &str = "No moderator here can receive reports yet, so this wasn't sent.";
        let c = self.community().ok_or(NOBODY)?;
        let author = author_of(c, sealed);
        let whose = Whose {
            log: Some(c),
            accounts: self.accounts,
        };
        let moderates = |who: &PublicKey| {
            c.channel_permissions(who, filing.channel, self.seen.now)
                .contains(Permissions::MANAGE_MESSAGES)
        };
        let mut by_moderator: BTreeMap<PublicKey, Vec<(u64, PublicKey, [u8; 32])>> =
            BTreeMap::new();
        for signed in keys {
            let Ok((device, seal)) = report::verify_report_key(signed) else {
                continue;
            };
            let owner = (c.members.iter())
                .find_map(|(id, m)| Some((*id, m.account.known()?.device(&device)?.added_at)))
                .filter(|(id, _)| whose.lists(id, &device));
            let Some((member, added)) = owner else {
                continue;
            };
            if Some(member) != author && moderates(&member) {
                by_moderator
                    .entry(member)
                    .or_default()
                    .push((added, device, seal));
            }
        }
        if by_moderator.is_empty() {
            return Err(if author.is_some_and(|a| moderates(&a)) {
                "No moderator but who wrote this message can receive reports here yet, so this wasn't sent."
            } else {
                NOBODY
            });
        }
        // Every moderator the replay shows here, key or none, so a report
        // that reached only some of them says so.
        let others = c.members.keys().filter(|m| Some(**m) != author);
        let moderators = others.filter(|m| moderates(m)).count();
        for devices in by_moderator.values_mut() {
            devices.sort_by_key(|d| std::cmp::Reverse(d.0));
        }
        // One device per moderator comes first, so up to 50 are reached.
        let most = by_moderator.values().map(Vec::len).max().unwrap_or(0);
        let in_turn = |round| by_moderator.values().filter_map(move |d| d.get(round));
        let chosen = (0..most).flat_map(in_turn).take(MAX_COPIES);
        let chosen: Vec<_> = chosen.map(|(_, device, seal)| (*device, *seal)).collect();
        let (channel, message) = (filing.channel, filing.message);
        let body = pb::ReportBody {
            channel,
            message,
            sealed_message: sealed.to_vec(),
            reason: filing.reason.into(),
            comment: filing.comment.clone(),
        };
        let (body, copies) = report::seal(&chosen, &body);
        Ok(ToFile {
            request: pb::SubmitReport {
                channel,
                message,
                copies,
                body,
                ..Default::default()
            },
            reached: by_moderator.len().min(MAX_COPIES),
            moderators,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn one() -> Filings {
        let mut filings = Filings::default();
        filings.push(Filing::on(7), vec![1]);
        filings
    }

    fn made(token: u8) -> ToFile {
        ToFile {
            request: pb::SubmitReport {
                channel: 7,
                message: 1,
                body: vec![token],
                ..Default::default()
            },
            reached: 1,
            moderators: 2,
        }
    }

    #[test]
    fn a_report_whose_answer_was_lost_goes_again_as_it_was() {
        let mut filings = one();
        assert_eq!(filings.next(), Next::Make(7));
        filings.sent(Some(made(1)));
        assert_eq!((filings.next(), filings.waits_in()), (Next::Nothing, None));
        filings.disconnected();
        assert_eq!(filings.next(), Next::Again(Box::new(made(1).request)));
        filings.sent(None);
        assert_eq!(filings.taken(), Some((7, 1, 1, 2)));
        assert_eq!(filings.next(), Next::Nothing);
    }

    #[test]
    fn a_refused_report_is_made_anew_but_not_for_ever() {
        for (code, times) in [
            (ErrorCode::StaleToken, STALE_AT_MOST),
            (ErrorCode::NotPermitted, REFUSED_AT_MOST),
            (ErrorCode::NotFound, 1),
        ] {
            let mut filings = one();
            for _ in 1..times {
                filings.sent(Some(made(1)));
                assert_eq!(filings.refused(code), Some(Refused::MadeAnew));
                assert_eq!(filings.next(), Next::Make(7));
            }
            filings.sent(Some(made(1)));
            assert_eq!(filings.refused(code), Some(Refused::GivenUp(7)));
            assert_eq!(filings.refused(code), None);
        }
    }

    #[test]
    fn the_person_is_told_once_that_a_report_waits() {
        let mut filings = one();
        assert_eq!(filings.tell_waits(), Some(7));
        assert_eq!(filings.tell_waits(), None);
        filings.push(Filing::on(8), vec![1]);
        filings.taken();
        assert_eq!(filings.tell_waits(), Some(8));
    }
}
